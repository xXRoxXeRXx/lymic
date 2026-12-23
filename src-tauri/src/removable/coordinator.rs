use super::model::{ActiveRemovableVolumes, VolumeEvent, VolumeInfo, VolumeRemoval};
use crate::watched_folders::{
    FolderScanTrigger, FolderWatcher, NotifyFolderWatcher, TauriFolderScanTrigger,
};
use sqlx::SqlitePool;

pub(crate) trait VolumeEventEmitter: Send + Sync {
    fn emit_volume_detected(&self, volume: &VolumeInfo) -> Result<(), String>;
    fn emit_volume_remounted(&self, volume: &VolumeInfo) -> Result<(), String>;
    fn emit_volume_removed(&self, volume_id: &str) -> Result<(), String>;
}

pub(crate) struct RemovableVolumeCoordinator<E, W, T> {
    pool: SqlitePool,
    emitter: E,
    watcher: W,
    scan_trigger: T,
    active_volumes: Option<ActiveRemovableVolumes>,
}

impl<'a>
    RemovableVolumeCoordinator<
        tauri::AppHandle,
        NotifyFolderWatcher<'a>,
        TauriFolderScanTrigger<'a>,
    >
{
    pub(crate) fn for_tauri(app: &'a tauri::AppHandle, pool: &'a SqlitePool) -> Self {
        Self::new(
            pool.clone(),
            app.clone(),
            NotifyFolderWatcher::for_tauri(app),
            TauriFolderScanTrigger { app },
        )
    }
}

impl<E, W, T> RemovableVolumeCoordinator<E, W, T>
where
    E: VolumeEventEmitter,
    W: FolderWatcher,
    T: FolderScanTrigger,
{
    pub(crate) fn new(pool: SqlitePool, emitter: E, watcher: W, scan_trigger: T) -> Self {
        Self {
            pool,
            emitter,
            watcher,
            scan_trigger,
            active_volumes: None,
        }
    }

    pub(crate) fn with_active_volumes(mut self, active_volumes: ActiveRemovableVolumes) -> Self {
        self.active_volumes = Some(active_volumes);
        self
    }

    pub(crate) async fn handle_event(&self, event: VolumeEvent) -> Result<(), String> {
        match event {
            VolumeEvent::Arrival(volume) => {
                if let Some(ref active) = self.active_volumes {
                    active.insert(volume.clone());
                }

                self.release_paths_of_absent_volumes(&volume).await?;
                self.bind_existing_folders(&volume).await?;

                let bindings =
                    crate::db::get_removable_folders_by_volume(&self.pool, &volume.volume_id)
                        .await
                        .map_err(|e| e.to_string())?;

                if bindings.is_empty() {
                    self.emitter.emit_volume_detected(&volume)?;
                } else {
                    let folders = crate::db::get_folders(&self.pool)
                        .await
                        .map_err(|e| e.to_string())?;

                    for binding in bindings {
                        if let Some(folder) =
                            folders.iter().find(|f| f.id == binding.watched_folder_id)
                        {
                            let candidate_path = if binding.relative_path.is_empty() {
                                std::path::PathBuf::from(&volume.mount_path)
                            } else {
                                std::path::Path::new(&volume.mount_path)
                                    .join(&binding.relative_path)
                            };
                            let norm_new =
                                crate::media::paths::normalize_path_lexical(&candidate_path);
                            let norm_new_str = norm_new.to_string_lossy().to_string();

                            let norm_current = crate::media::paths::normalize_path_lexical(
                                std::path::Path::new(&folder.path),
                            );
                            let norm_current_str = norm_current.to_string_lossy().to_string();

                            let path_changed = norm_current_str != norm_new_str;

                            if path_changed {
                                crate::db::remap_watched_folder_path(
                                    &self.pool,
                                    folder.id,
                                    &folder.path,
                                    &norm_new_str,
                                )
                                .await
                                .map_err(|e| e.to_string())?;
                            }
                            // An existing watch can belong to the old mount, or to the empty
                            // mount point the volume now covers, so it is always replaced.
                            // Failing to release it must not block watching the new path.
                            let _ = self.watcher.unwatch(&folder.path).await;
                            self.watcher.watch_available(&norm_new_str).await?;

                            crate::db::reset_failed_queue_items_for_folder(
                                &self.pool,
                                &norm_new_str,
                            )
                            .await
                            .map_err(|e| e.to_string())?;

                            // Scan the folder as persisted: the remap stores a canonical path
                            // form that can differ from the raw mount-derived path.
                            let remounted_folder = if path_changed {
                                crate::db::get_folders(&self.pool)
                                    .await
                                    .map_err(|e| e.to_string())?
                                    .into_iter()
                                    .find(|f| f.id == folder.id)
                                    .ok_or_else(|| {
                                        format!(
                                            "Remounted folder {} disappeared after remap",
                                            folder.id
                                        )
                                    })?
                            } else {
                                folder.clone()
                            };
                            self.scan_trigger.trigger_folder_scan(
                                remounted_folder,
                                crate::sync::SyncSource::RemovableMediaReconnect,
                            );

                            // Event delivery must not prevent the path remap, watcher
                            // reconciliation, or remount scan from completing. At this point
                            // any error is reported by the background event consumer.
                            self.emitter.emit_volume_remounted(&volume)?;
                        }
                    }
                }
                Ok(())
            }
            VolumeEvent::Removal(removal) => {
                let volume_info = match &removal {
                    VolumeRemoval::VolumeId(id) => {
                        self.active_volumes.as_ref().and_then(|a| a.get(id))
                    }
                    VolumeRemoval::MountPath(path) => self
                        .active_volumes
                        .as_ref()
                        .and_then(|a| a.find_by_mount_path(path)),
                };
                let volume_id = match (&volume_info, &removal) {
                    (Some(info), _) => info.volume_id.clone(),
                    (None, VolumeRemoval::VolumeId(id)) => id.clone(),
                    (None, VolumeRemoval::MountPath(path)) => path.clone(),
                };

                if let Some(ref active) = self.active_volumes {
                    match &removal {
                        VolumeRemoval::VolumeId(id) => active.remove(id),
                        VolumeRemoval::MountPath(path) => active.remove_by_mount_path(path),
                    }
                }

                self.emitter.emit_volume_removed(&volume_id)?;

                let bindings = crate::db::get_removable_folders_by_volume(&self.pool, &volume_id)
                    .await
                    .map_err(|e| e.to_string())?;

                let folders = crate::db::get_folders(&self.pool)
                    .await
                    .map_err(|e| e.to_string())?;

                for binding in bindings {
                    if let Some(folder) = folders.iter().find(|f| f.id == binding.watched_folder_id)
                    {
                        self.watcher.unwatch(&folder.path).await.map_err(|error| {
                            format!(
                                "Could not unwatch unavailable path '{}': {error}",
                                folder.path
                            )
                        })?;
                    }
                }

                Ok(())
            }
        }
    }

    /// Mount paths are reused: drive letters on Windows, volume labels elsewhere. A folder keeps the
    /// last path of its volume while that volume is absent, so when `arrived` takes over the path,
    /// the folder and its sync records move to a placeholder that no volume can be mounted at.
    /// The folder is remapped from there once its own volume returns.
    async fn release_paths_of_absent_volumes(&self, arrived: &VolumeInfo) -> Result<(), String> {
        let bindings = crate::db::get_all_removable_folders(&self.pool)
            .await
            .map_err(|e| e.to_string())?;
        let folders = crate::db::get_folders(&self.pool)
            .await
            .map_err(|e| e.to_string())?;

        for binding in bindings {
            if binding.volume_id == arrived.volume_id {
                continue;
            }
            let Some(folder) = folders.iter().find(|f| f.id == binding.watched_folder_id) else {
                continue;
            };
            let is_on = |volume: &VolumeInfo| {
                crate::media::paths::path_is_within(
                    std::path::Path::new(&folder.path),
                    std::path::Path::new(&volume.mount_path),
                )
            };
            // The folder's own volume can be mounted inside the arrived one.
            let is_connected = self
                .active_volumes
                .as_ref()
                .and_then(|active| active.get(&binding.volume_id))
                .is_some_and(|own_volume| is_on(&own_volume));
            if is_connected || !is_on(arrived) {
                continue;
            }

            let _ = self.watcher.unwatch(&folder.path).await;
            let placeholder = disconnected_folder_path(folder.id, &binding.relative_path);
            crate::db::remap_watched_folder_path(&self.pool, folder.id, &folder.path, &placeholder)
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Binds Watched Folders that were added on this volume before it could be detected.
    async fn bind_existing_folders(&self, volume: &VolumeInfo) -> Result<(), String> {
        let active_volumes = self.active_volumes.clone().unwrap_or_else(|| {
            let only_this = ActiveRemovableVolumes::new();
            only_this.insert(volume.clone());
            only_this
        });
        let mut bindings = crate::db::get_all_removable_folders(&self.pool)
            .await
            .map_err(|e| e.to_string())?;
        let folders = crate::db::get_folders(&self.pool)
            .await
            .map_err(|e| e.to_string())?;

        for folder in folders {
            if bindings.iter().any(|b| b.watched_folder_id == folder.id) {
                continue;
            }
            let path = std::path::Path::new(&folder.path);
            let Some(detected) =
                crate::watched_folders::detect_removable_binding_for_path(&active_volumes, path)
                    .filter(|detected| detected.volume_id() == volume.volume_id)
            else {
                continue;
            };
            let is_taken = bindings.iter().any(|b| {
                b.volume_id == volume.volume_id && b.relative_path == detected.relative_path()
            });
            // Another volume at the same mount path does not have to contain the folder.
            let exists = tokio::fs::metadata(path)
                .await
                .is_ok_and(|metadata| metadata.is_dir());
            if is_taken || !exists {
                continue;
            }
            crate::db::bind_removable_folder(
                &self.pool,
                folder.id,
                detected.volume_id(),
                detected.relative_path(),
            )
            .await
            .map_err(|e| e.to_string())?;
            bindings.push(crate::db::RemovableFolderBinding {
                watched_folder_id: folder.id,
                volume_id: volume.volume_id.clone(),
                relative_path: detected.relative_path().to_string(),
            });
        }
        Ok(())
    }
}

/// Relative and starting with a name that Windows rejects, so it never matches a real folder.
fn disconnected_folder_path(folder_id: i64, relative_path: &str) -> String {
    format!("disconnected-volume:/{folder_id}/{relative_path}")
}
