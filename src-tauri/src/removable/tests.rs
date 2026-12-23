use super::*;
use sqlx::{
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    SqlitePool,
};
use std::sync::{Arc, Mutex};

async fn test_pool() -> SqlitePool {
    let database_name = format!("lymic_test_{}", uuid::Uuid::new_v4());
    let uri = format!("sqlite:file:{}?mode=memory&cache=private", database_name);
    let options: SqliteConnectOptions = uri.parse().unwrap();
    let options = options.foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    pool
}

#[derive(Default, Clone)]
struct MockEmitter {
    detected: Arc<Mutex<Vec<VolumeInfo>>>,
    remounted: Arc<Mutex<Vec<VolumeInfo>>>,
    removed: Arc<Mutex<Vec<String>>>,
}

impl VolumeEventEmitter for MockEmitter {
    fn emit_volume_detected(&self, volume: &VolumeInfo) -> Result<(), String> {
        self.detected.lock().unwrap().push(volume.clone());
        Ok(())
    }

    fn emit_volume_remounted(&self, volume: &VolumeInfo) -> Result<(), String> {
        self.remounted.lock().unwrap().push(volume.clone());
        Ok(())
    }

    fn emit_volume_removed(&self, volume_id: &str) -> Result<(), String> {
        self.removed.lock().unwrap().push(volume_id.to_string());
        Ok(())
    }
}

#[derive(Default, Clone)]
struct MockFolderWatcher {
    watched: Arc<Mutex<Vec<String>>>,
    unwatched: Arc<Mutex<Vec<String>>>,
    unwatch_error: Arc<Mutex<Option<String>>>,
}

impl crate::watched_folders::FolderWatcher for MockFolderWatcher {
    async fn watch_available(
        &self,
        path: &str,
    ) -> Result<crate::watcher::WatchRegistration, String> {
        self.watched.lock().unwrap().push(path.to_string());
        Ok(crate::watcher::WatchRegistration::Registered)
    }

    async fn unwatch(&self, path: &str) -> Result<(), String> {
        if let Some(ref err) = *self.unwatch_error.lock().unwrap() {
            return Err(err.clone());
        }
        self.unwatched.lock().unwrap().push(path.to_string());
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct TriggeredScan {
    folder: crate::db::WatchedFolder,
    source: crate::sync::SyncSource,
}

#[derive(Default, Clone)]
struct MockFolderScanTrigger {
    triggered: Arc<Mutex<Vec<TriggeredScan>>>,
}

impl crate::watched_folders::FolderScanTrigger for MockFolderScanTrigger {
    fn trigger_folder_scan(
        &self,
        folder: crate::db::WatchedFolder,
        source: crate::sync::SyncSource,
    ) {
        self.triggered
            .lock()
            .unwrap()
            .push(TriggeredScan { folder, source });
    }
}

#[derive(Default, Clone)]
struct TestCoordinatorDeps {
    emitter: MockEmitter,
    watcher: MockFolderWatcher,
    scan_trigger: MockFolderScanTrigger,
}

impl TestCoordinatorDeps {
    fn coordinator(
        &self,
        pool: SqlitePool,
    ) -> RemovableVolumeCoordinator<MockEmitter, MockFolderWatcher, MockFolderScanTrigger> {
        RemovableVolumeCoordinator::new(
            pool,
            self.emitter.clone(),
            self.watcher.clone(),
            self.scan_trigger.clone(),
        )
    }
}

#[tokio::test]
async fn unknown_volume_arrival_emits_removable_volume_detected() {
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    let coordinator = deps.coordinator(pool);

    let volume = VolumeInfo {
        volume_id: "{12345678-1234-1234-1234-123456789abc}".to_string(),
        mount_path: "E:\\".to_string(),
        display_name: "EOS_DIGITAL".to_string(),
    };

    coordinator
        .handle_event(VolumeEvent::Arrival(volume.clone()))
        .await
        .unwrap();

    let detected = deps.emitter.detected.lock().unwrap().clone();
    assert_eq!(detected.len(), 1);
    assert_eq!(detected[0], volume);
    assert!(deps.watcher.watched.lock().unwrap().is_empty());
    assert!(deps.scan_trigger.triggered.lock().unwrap().is_empty());
}

#[tokio::test]
async fn known_volume_remount_emits_remounted_without_a_detection_prompt() {
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    let coordinator = deps.coordinator(pool.clone());

    // Register a watched folder and bind it to the volume
    let initial_path = if cfg!(windows) {
        "D:\\DCIM"
    } else {
        "E:\\DCIM"
    };
    let folder_id = crate::db::add_folder(&pool, initial_path, None)
        .await
        .unwrap();
    let volume_id = "{12345678-1234-1234-1234-123456789abc}";
    crate::db::bind_removable_folder(&pool, folder_id, volume_id, "DCIM")
        .await
        .unwrap();

    let volume = VolumeInfo {
        volume_id: volume_id.to_string(),
        mount_path: "E:\\".to_string(),
        display_name: "EOS_DIGITAL".to_string(),
    };

    coordinator
        .handle_event(VolumeEvent::Arrival(volume.clone()))
        .await
        .unwrap();

    let detected = deps.emitter.detected.lock().unwrap().clone();
    assert_eq!(detected.len(), 0);
    assert_eq!(deps.emitter.remounted.lock().unwrap().as_slice(), &[volume]);
}

#[cfg(target_os = "windows")]
#[test]
fn windows_fixed_drive_is_not_treated_as_removable() {
    let result = windows::get_volume_info_for_drive('C');
    assert!(result.is_none());
}

#[cfg(target_os = "windows")]
#[test]
fn windows_startup_seeds_currently_mounted_removable_volumes() {
    let (tx, mut rx) = tokio::sync::mpsc::channel(26);
    let mounted_volume = VolumeInfo {
        volume_id: "{vol-startup}".to_string(),
        mount_path: "E:\\".to_string(),
        display_name: "STARTUP_SD".to_string(),
    };

    windows::seed_mounted_removable_volumes(&tx, |drive_letter| {
        (drive_letter == 'E').then_some(mounted_volume.clone())
    });

    assert_eq!(rx.try_recv().unwrap(), VolumeEvent::Arrival(mounted_volume));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn coordinator_arrival_and_removal_tracks_active_volumes() {
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    let active_volumes = ActiveRemovableVolumes::new();
    let coordinator = deps
        .coordinator(pool.clone())
        .with_active_volumes(active_volumes.clone());

    let volume = VolumeInfo {
        volume_id: "{vol-test-active}".to_string(),
        mount_path: "E:\\".to_string(),
        display_name: "ACTIVE_SD".to_string(),
    };

    assert!(active_volumes.get(&volume.volume_id).is_none());

    coordinator
        .handle_event(VolumeEvent::Arrival(volume.clone()))
        .await
        .unwrap();

    assert_eq!(active_volumes.get(&volume.volume_id), Some(volume.clone()));

    coordinator
        .handle_event(VolumeEvent::Removal(VolumeRemoval::MountPath(
            volume.mount_path.clone(),
        )))
        .await
        .unwrap();

    assert!(active_volumes.get(&volume.volume_id).is_none());
}

#[tokio::test]
async fn known_volume_arrival_with_changed_mount_remaps_path_reconciles_watcher_and_triggers_scan()
{
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    let coordinator = deps.coordinator(pool.clone());

    let volume_id = "{12345678-1234-1234-1234-123456789abc}";
    let initial_path = if cfg!(windows) {
        "E:\\DCIM"
    } else {
        "/media/user/OLD/DCIM"
    };
    let new_mount = if cfg!(windows) {
        "F:\\"
    } else {
        "/media/user/NEW"
    };
    let expected_new_path = if cfg!(windows) {
        "F:\\DCIM"
    } else {
        "/media/user/NEW/DCIM"
    };

    let target_album_id = crate::immich::AlbumId::new("album-sd-1");
    let folder_id = crate::db::add_folder(&pool, initial_path, Some(&target_album_id))
        .await
        .unwrap();
    crate::db::update_exclusion_patterns(&pool, folder_id, &["*.tmp".to_string()])
        .await
        .unwrap();
    crate::db::bind_removable_folder(&pool, folder_id, volume_id, "DCIM")
        .await
        .unwrap();

    // Populate sync_state
    let asset_path = format!("{}/100EOS/IMG_0001.JPG", initial_path);
    crate::db::update_sync_state(
        &pool,
        &asset_path,
        "hash1",
        100,
        1000,
        "SYNCED",
        Some("rem1"),
    )
    .await
    .unwrap();

    let volume = VolumeInfo {
        volume_id: volume_id.to_string(),
        mount_path: new_mount.to_string(),
        display_name: "EOS_DIGITAL".to_string(),
    };

    coordinator
        .handle_event(VolumeEvent::Arrival(volume))
        .await
        .unwrap();

    // 1. User prompts are suppressed
    let detected = deps.emitter.detected.lock().unwrap().clone();
    assert_eq!(detected.len(), 0);

    // 2. Watched folder is remapped in DB
    let folders = crate::db::get_folders(&pool).await.unwrap();
    let folder = folders.iter().find(|f| f.id == folder_id).unwrap();
    let norm_expected =
        crate::media::paths::canonicalize_folder_path(std::path::Path::new(expected_new_path))
            .to_string_lossy()
            .to_string();
    assert_eq!(folder.path, norm_expected);

    // 3. sync_state is remapped
    let old_state = sqlx::query("SELECT local_path FROM sync_state WHERE local_path = ?")
        .bind(&asset_path)
        .fetch_optional(&pool)
        .await
        .unwrap();
    assert!(old_state.is_none());

    // 4. Watcher was reconciled with old path unwatched and new path watched via shared FolderWatcher
    let unwatched = deps.watcher.unwatched.lock().unwrap().clone();
    assert_eq!(unwatched, vec![initial_path.to_string()]);
    let watched = deps.watcher.watched.lock().unwrap().clone();
    assert_eq!(watched, vec![norm_expected.clone()]);

    // 5. Media scan was triggered via shared FolderScanTrigger preserving folder metadata
    let triggered = deps.scan_trigger.triggered.lock().unwrap().clone();
    assert_eq!(triggered.len(), 1);
    assert_eq!(triggered[0].folder.id, folder_id);
    assert_eq!(triggered[0].folder.path, norm_expected);
    assert_eq!(triggered[0].folder.target_album_id, Some(target_album_id));
    assert_eq!(
        triggered[0].folder.exclusion_patterns,
        vec!["*.tmp".to_string()]
    );
    assert_eq!(
        triggered[0].source,
        crate::sync::SyncSource::RemovableMediaReconnect
    );
}

#[tokio::test]
async fn known_volume_arrival_with_same_mount_reconciles_watcher_and_triggers_scan_without_remapping(
) {
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    let coordinator = deps.coordinator(pool.clone());

    let volume_id = "{12345678-1234-1234-1234-123456789abc}";
    let mount_path = if cfg!(windows) {
        "E:\\"
    } else {
        "/media/user/SD"
    };
    let folder_path = if cfg!(windows) {
        "E:\\DCIM"
    } else {
        "/media/user/SD/DCIM"
    };

    let folder_id = crate::db::add_folder(&pool, folder_path, None)
        .await
        .unwrap();
    crate::db::bind_removable_folder(&pool, folder_id, volume_id, "DCIM")
        .await
        .unwrap();

    let volume = VolumeInfo {
        volume_id: volume_id.to_string(),
        mount_path: mount_path.to_string(),
        display_name: "EOS_DIGITAL".to_string(),
    };

    coordinator
        .handle_event(VolumeEvent::Arrival(volume))
        .await
        .unwrap();

    let detected = deps.emitter.detected.lock().unwrap().clone();
    assert_eq!(detected.len(), 0);

    // The watch is replaced although the path is identical: the previous one can belong to the
    // empty mount point the volume now covers.
    let norm_path =
        crate::media::paths::canonicalize_folder_path(std::path::Path::new(folder_path))
            .to_string_lossy()
            .to_string();
    assert_eq!(
        *deps.watcher.unwatched.lock().unwrap(),
        vec![norm_path.clone()]
    );
    let watched = deps.watcher.watched.lock().unwrap().clone();
    assert_eq!(watched, vec![norm_path.clone()]);

    // Scan triggered
    let triggered = deps.scan_trigger.triggered.lock().unwrap().clone();
    assert_eq!(triggered.len(), 1);
    assert_eq!(triggered[0].folder.path, norm_path);
    assert_eq!(
        triggered[0].source,
        crate::sync::SyncSource::RemovableMediaReconnect
    );
}

#[tokio::test]
async fn volume_removal_clears_active_volumes_emits_removal_and_unwatches_bound_folders_without_deleting_rows(
) {
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    let active_volumes = ActiveRemovableVolumes::new();
    let coordinator = deps
        .coordinator(pool.clone())
        .with_active_volumes(active_volumes.clone());

    let volume_id = "{12345678-1234-1234-1234-123456789abc}";
    let mount_path = if cfg!(windows) {
        "E:\\"
    } else {
        "/media/user/SD"
    };
    let folder_path = if cfg!(windows) {
        "E:\\DCIM"
    } else {
        "/media/user/SD/DCIM"
    };

    let folder_id = crate::db::add_folder(&pool, folder_path, None)
        .await
        .unwrap();
    crate::db::bind_removable_folder(&pool, folder_id, volume_id, "DCIM")
        .await
        .unwrap();

    let volume = VolumeInfo {
        volume_id: volume_id.to_string(),
        mount_path: mount_path.to_string(),
        display_name: "EOS_DIGITAL".to_string(),
    };
    active_volumes.insert(volume.clone());

    // When card removal event arrives (by drive path or volume id):
    coordinator
        .handle_event(VolumeEvent::Removal(VolumeRemoval::MountPath(
            mount_path.to_string(),
        )))
        .await
        .unwrap();

    // 1. Clears active volume
    assert!(active_volumes.get(volume_id).is_none());

    // 2. Emits removal event with volume_id to clear pending prompt
    let removed = deps.emitter.removed.lock().unwrap().clone();
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0], volume_id);

    // 3. Reconciles bound folder as unavailable via shared FolderWatcher::unwatch
    let norm_path =
        crate::media::paths::canonicalize_folder_path(std::path::Path::new(folder_path))
            .to_string_lossy()
            .to_string();
    let unwatched = deps.watcher.unwatched.lock().unwrap().clone();
    assert_eq!(unwatched, vec![norm_path]);

    // 4. Folder and binding rows are NOT deleted from SQLite
    let folders = crate::db::get_folders(&pool).await.unwrap();
    assert_eq!(folders.len(), 1);
    assert_eq!(folders[0].id, folder_id);

    let binding = crate::db::get_removable_folder_binding(&pool, folder_id)
        .await
        .unwrap();
    assert!(binding.is_some());
}

#[tokio::test]
async fn manual_folder_addition_detects_removable_volume_and_persists_binding() {
    let pool = test_pool().await;
    let active_volumes = ActiveRemovableVolumes::new();

    let volume_id = "{99999999-1234-1234-1234-123456789abc}";
    let mount_path = if cfg!(windows) {
        "G:\\"
    } else {
        "/media/user/CARD"
    };
    let folder_path = if cfg!(windows) {
        "G:\\DCIM\\100MEDIA"
    } else {
        "/media/user/CARD/DCIM/100MEDIA"
    };

    active_volumes.insert(VolumeInfo {
        volume_id: volume_id.to_string(),
        mount_path: mount_path.to_string(),
        display_name: "SONY_SD".to_string(),
    });

    // Detect binding as add_folder does
    let params = crate::watched_folders::RegisterFolderParams::from_local_path(
        folder_path,
        None,
        Some(&active_volumes),
    );
    assert!(params.removable_binding().is_some());
    let binding = params.removable_binding().unwrap();
    assert_eq!(binding.volume_id(), volume_id);
    assert_eq!(binding.relative_path(), "DCIM/100MEDIA");

    // Add folder with this detected binding
    let folder_id = crate::db::add_folder(&pool, folder_path, None)
        .await
        .unwrap();
    crate::db::bind_removable_folder(
        &pool,
        folder_id,
        binding.volume_id(),
        binding.relative_path(),
    )
    .await
    .unwrap();

    let stored_binding = crate::db::get_removable_folder_binding(&pool, folder_id)
        .await
        .unwrap();
    assert_eq!(
        stored_binding,
        Some(crate::db::RemovableFolderBinding {
            watched_folder_id: folder_id,
            volume_id: volume_id.to_string(),
            relative_path: "DCIM/100MEDIA".to_string(),
        })
    );
}

#[tokio::test]
async fn reconnecting_known_volume_resets_failed_queue_items_for_folder_to_pending() {
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    let coordinator = deps.coordinator(pool.clone());

    let volume_id = "{12345678-1234-1234-1234-123456789abc}";
    let mount_path = if cfg!(windows) {
        "E:\\"
    } else {
        "/media/user/SD"
    };
    let folder_path = if cfg!(windows) {
        "E:\\DCIM"
    } else {
        "/media/user/SD/DCIM"
    };
    let norm_folder =
        crate::media::paths::canonicalize_folder_path(std::path::Path::new(folder_path))
            .to_string_lossy()
            .to_string();

    let folder_id = crate::db::add_folder(&pool, folder_path, None)
        .await
        .unwrap();
    crate::db::bind_removable_folder(&pool, folder_id, volume_id, "DCIM")
        .await
        .unwrap();

    // Populate sync_queue with a failed item in this removable folder and an unrelated folder
    let card_asset = format!("{}/IMG_0001.JPG", norm_folder);
    let other_asset = if cfg!(windows) {
        "C:\\Local\\IMG_9999.JPG"
    } else {
        "/home/user/IMG_9999.JPG"
    };

    sqlx::query(
        "INSERT INTO sync_queue (job_id, sequence, local_path, size, last_modified, status, upload_unit_id, is_primary, failure_reason) \
         VALUES (1, 1, ?, 100, 1000, 'FAILED', 'unit-1', 1, 'Card was removed mid-flight'), \
                (1, 2, ?, 200, 2000, 'FAILED', 'unit-2', 1, 'Server error')",
    )
    .bind(&card_asset)
    .bind(other_asset)
    .execute(&pool)
    .await
    .unwrap();

    crate::db::mark_sync_failed(&pool, &card_asset, 1000, 100, "Card was removed mid-flight")
        .await
        .unwrap();
    crate::db::mark_sync_failed(&pool, other_asset, 2000, 200, "Server error")
        .await
        .unwrap();

    let volume = VolumeInfo {
        volume_id: volume_id.to_string(),
        mount_path: mount_path.to_string(),
        display_name: "EOS_DIGITAL".to_string(),
    };

    coordinator
        .handle_event(VolumeEvent::Arrival(volume))
        .await
        .unwrap();

    // The card asset in sync_queue should be reset to PENDING and failure_reason cleared
    let card_queue_status: (String, Option<String>) =
        sqlx::query_as("SELECT status, failure_reason FROM sync_queue WHERE local_path = ?")
            .bind(&card_asset)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(card_queue_status.0, "PENDING");
    assert!(card_queue_status.1.is_none());

    // The unrelated other asset should remain FAILED
    let other_queue_status: (String, Option<String>) =
        sqlx::query_as("SELECT status, failure_reason FROM sync_queue WHERE local_path = ?")
            .bind(other_asset)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(other_queue_status.0, "FAILED");
    assert_eq!(other_queue_status.1.as_deref(), Some("Server error"));

    // Media scan was triggered for the folder
    let triggered = deps.scan_trigger.triggered.lock().unwrap().clone();
    assert_eq!(triggered.len(), 1);
    assert_eq!(triggered[0].folder.path, norm_folder);
    assert_eq!(
        triggered[0].source,
        crate::sync::SyncSource::RemovableMediaReconnect
    );
}

#[tokio::test]
async fn volume_removal_during_active_sync_transitions_inflight_to_failed_and_resumes_on_reconnect()
{
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    let active_volumes = ActiveRemovableVolumes::new();
    let coordinator = deps
        .coordinator(pool.clone())
        .with_active_volumes(active_volumes.clone());

    let volume_id = "{abcdef12-3456-7890-abcd-ef1234567890}";
    let mount_path = if cfg!(windows) {
        "E:\\"
    } else {
        "/media/user/SD"
    };
    let folder_path = if cfg!(windows) {
        "E:\\DCIM\\100NIKON"
    } else {
        "/media/user/SD/DCIM/100NIKON"
    };
    let norm_folder =
        crate::media::paths::canonicalize_folder_path(std::path::Path::new(folder_path))
            .to_string_lossy()
            .to_string();

    let folder_id = crate::db::add_folder(&pool, folder_path, None)
        .await
        .unwrap();
    crate::db::bind_removable_folder(&pool, folder_id, volume_id, "DCIM/100NIKON")
        .await
        .unwrap();

    let volume = VolumeInfo {
        volume_id: volume_id.to_string(),
        mount_path: mount_path.to_string(),
        display_name: "NIKON_CARD".to_string(),
    };
    active_volumes.insert(volume.clone());

    // 1. Asset is queued for active sync
    let asset_path = format!("{}/DSC_0001.JPG", norm_folder);
    sqlx::query(
        "INSERT INTO sync_queue (job_id, sequence, local_path, size, last_modified, status, upload_unit_id, is_primary) \
         VALUES (1, 1, ?, 1024, 1700000000, 'PENDING', 'unit-nikon-1', 1)",
    )
    .bind(&asset_path)
    .execute(&pool)
    .await
    .unwrap();

    // 2. Active upload encounters card disconnection mid-flight
    let mid_flight_error = "Device disconnected or I/O error during upload stream";
    crate::db::mark_sync_failed(&pool, &asset_path, 1700000000, 1024, mid_flight_error)
        .await
        .unwrap();
    crate::db::finalize_queued_block(&pool, &[(asset_path.clone(), "FAILED".to_string())])
        .await
        .unwrap();

    // 3. Platform volume removal event arrives
    coordinator
        .handle_event(VolumeEvent::Removal(VolumeRemoval::MountPath(
            mount_path.to_string(),
        )))
        .await
        .unwrap();

    // Verification: Active volume removed, watcher unwatched, queue & state are in recoverable failure
    assert!(active_volumes.get(volume_id).is_none());
    let unwatched = deps.watcher.unwatched.lock().unwrap().clone();
    assert_eq!(unwatched.len(), 1);
    assert_eq!(unwatched[0], norm_folder);

    let queue_status: (String, Option<String>) =
        sqlx::query_as("SELECT status, failure_reason FROM sync_queue WHERE local_path = ?")
            .bind(&asset_path)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(queue_status.0, "FAILED");

    // 4. Card is reconnected
    coordinator
        .handle_event(VolumeEvent::Arrival(volume))
        .await
        .unwrap();

    // Verification: Failed queue item automatically resets to PENDING ready to resume
    let queue_status_reconnected: (String, Option<String>) =
        sqlx::query_as("SELECT status, failure_reason FROM sync_queue WHERE local_path = ?")
            .bind(&asset_path)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(queue_status_reconnected.0, "PENDING");
    assert!(queue_status_reconnected.1.is_none());

    // Rescan triggered
    let triggered = deps.scan_trigger.triggered.lock().unwrap().clone();
    assert_eq!(triggered.len(), 1);
    assert_eq!(triggered[0].folder.path, norm_folder);
    assert_eq!(
        triggered[0].source,
        crate::sync::SyncSource::RemovableMediaReconnect
    );
}

#[tokio::test]
async fn volume_removal_by_volume_id_clears_active_volumes_and_unwatches() {
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    let coordinator = deps.coordinator(pool.clone());

    let volume_id = "vol-test-id-123";
    let mount_path = "E:/";
    let folder_path = "E:/DCIM";

    let folder_id = crate::db::add_folder(&pool, folder_path, None)
        .await
        .unwrap();
    crate::db::bind_removable_folder(&pool, folder_id, volume_id, "DCIM")
        .await
        .unwrap();

    let active_volumes = ActiveRemovableVolumes::new();
    let volume = VolumeInfo {
        volume_id: volume_id.to_string(),
        mount_path: mount_path.to_string(),
        display_name: "EOS_DIGITAL".to_string(),
    };
    active_volumes.insert(volume.clone());

    let coordinator = coordinator.with_active_volumes(active_volumes.clone());

    // Send removal by VolumeId directly
    coordinator
        .handle_event(VolumeEvent::Removal(VolumeRemoval::VolumeId(
            volume_id.to_string(),
        )))
        .await
        .unwrap();

    // 1. Clears active volume
    assert!(active_volumes.get(volume_id).is_none());

    // 2. Emits removal event with volume_id
    let removed = deps.emitter.removed.lock().unwrap().clone();
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0], volume_id);

    // 3. Unwatches bound folder
    let unwatched = deps.watcher.unwatched.lock().unwrap().clone();
    assert_eq!(unwatched.len(), 1);
    assert_eq!(unwatched[0], folder_path);
}

#[tokio::test]
async fn volume_removal_propagates_unwatch_error_with_path_context_when_unwatch_fails() {
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    *deps.watcher.unwatch_error.lock().unwrap() = Some("simulated unwatch failure".to_string());

    let coordinator = deps.coordinator(pool.clone());

    let volume_id = "vol-error-test";
    let folder_path = "E:/DCIM";

    let folder_id = crate::db::add_folder(&pool, folder_path, None)
        .await
        .unwrap();
    crate::db::bind_removable_folder(&pool, folder_id, volume_id, "DCIM")
        .await
        .unwrap();

    let active_volumes = ActiveRemovableVolumes::new();
    let volume = VolumeInfo {
        volume_id: volume_id.to_string(),
        mount_path: "E:/".to_string(),
        display_name: "EOS_DIGITAL".to_string(),
    };
    active_volumes.insert(volume.clone());

    let coordinator = coordinator.with_active_volumes(active_volumes);

    let result = coordinator
        .handle_event(VolumeEvent::Removal(VolumeRemoval::VolumeId(
            volume_id.to_string(),
        )))
        .await;

    assert!(result.is_err());
    assert_eq!(
        result.unwrap_err(),
        "Could not unwatch unavailable path 'E:/DCIM': simulated unwatch failure"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn remount_scan_uses_the_persisted_folder_path_for_a_volume_root_mount() {
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    let coordinator = deps.coordinator(pool.clone());

    let volume_id = "{12345678-1234-1234-1234-123456789abc}";
    let folder_id = crate::db::add_folder(&pool, "E:/", None).await.unwrap();
    crate::db::bind_removable_folder(&pool, folder_id, volume_id, "")
        .await
        .unwrap();

    coordinator
        .handle_event(VolumeEvent::Arrival(VolumeInfo {
            volume_id: volume_id.to_string(),
            mount_path: "f:/".to_string(),
            display_name: "EOS_DIGITAL".to_string(),
        }))
        .await
        .unwrap();

    let persisted = crate::db::get_folders(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|f| f.id == folder_id)
        .unwrap();
    let triggered = deps.scan_trigger.triggered.lock().unwrap().clone();
    assert_eq!(triggered.len(), 1);
    assert_eq!(triggered[0].folder.path, persisted.path);
}

fn volume_at(volume_id: &str, mount_path: &str) -> VolumeInfo {
    VolumeInfo {
        volume_id: volume_id.to_string(),
        mount_path: mount_path.to_string(),
        display_name: "EOS_DIGITAL".to_string(),
    }
}

async fn folder_path(pool: &SqlitePool, folder_id: i64) -> std::path::PathBuf {
    let folders = crate::db::get_folders(pool).await.unwrap();
    let folder = folders.into_iter().find(|f| f.id == folder_id).unwrap();
    crate::media::paths::normalize_path_lexical(std::path::Path::new(&folder.path))
}

async fn synced_paths(pool: &SqlitePool) -> Vec<(String, std::path::PathBuf)> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT file_hash, local_path FROM sync_state ORDER BY file_hash")
            .fetch_all(pool)
            .await
            .unwrap();
    rows.into_iter()
        .map(|(hash, path)| {
            let path = crate::media::paths::normalize_path_lexical(std::path::Path::new(&path));
            (hash, path)
        })
        .collect()
}

#[tokio::test]
async fn cards_that_reuse_one_mount_path_keep_their_own_folder_and_sync_records() {
    let (first_mount, second_mount) = if cfg!(windows) {
        ("E:\\", "F:\\")
    } else {
        ("/media/user/EOS_DIGITAL", "/media/user/EOS_DIGITAL1")
    };
    let on = |mount: &str, path: &str| {
        crate::media::paths::normalize_path_lexical(&std::path::Path::new(mount).join(path))
    };
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    let active = ActiveRemovableVolumes::new();
    let coordinator = deps
        .coordinator(pool.clone())
        .with_active_volumes(active.clone());

    let mut folder_ids = Vec::new();
    for (card, mount) in [("card-a", first_mount), ("card-b", second_mount)] {
        let path = on(mount, "DCIM");
        let id = crate::db::add_folder(&pool, &path.to_string_lossy(), None)
            .await
            .unwrap();
        crate::db::bind_removable_folder(&pool, id, card, "DCIM")
            .await
            .unwrap();
        // Cameras number their files alike, so the records collide on the shared path.
        sqlx::query(
            "INSERT INTO sync_state (local_path, file_hash, last_modified, size, status) \
             VALUES (?, ?, 1, 1, 'synced')",
        )
        .bind(path.join("IMG_1.JPG").to_string_lossy().to_string())
        .bind(card)
        .execute(&pool)
        .await
        .unwrap();
        folder_ids.push(id);
    }

    // Only the second card is inserted, and gets the path of the absent first one.
    coordinator
        .handle_event(VolumeEvent::Arrival(volume_at("card-b", first_mount)))
        .await
        .unwrap();
    assert_eq!(
        folder_path(&pool, folder_ids[1]).await,
        on(first_mount, "DCIM")
    );
    assert!(!folder_path(&pool, folder_ids[0])
        .await
        .starts_with(first_mount));
    let scans = deps.scan_trigger.triggered.lock().unwrap().clone();
    assert_eq!(scans.len(), 1);
    assert_eq!(scans[0].folder.id, folder_ids[1]);

    // The first card returns at a new path with its own records.
    coordinator
        .handle_event(VolumeEvent::Arrival(volume_at("card-a", second_mount)))
        .await
        .unwrap();
    assert_eq!(
        folder_path(&pool, folder_ids[0]).await,
        on(second_mount, "DCIM")
    );
    assert_eq!(
        synced_paths(&pool).await,
        [
            ("card-a".to_string(), on(second_mount, "DCIM/IMG_1.JPG")),
            ("card-b".to_string(), on(first_mount, "DCIM/IMG_1.JPG")),
        ]
    );
}

#[tokio::test]
async fn an_unknown_volume_does_not_take_over_a_folder_of_an_absent_one() {
    let mount = if cfg!(windows) {
        "E:\\"
    } else {
        "/media/user/SD"
    };
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    let coordinator = deps.coordinator(pool.clone());
    let folder_id = crate::db::add_folder(&pool, mount, None).await.unwrap();
    crate::db::bind_removable_folder(&pool, folder_id, "card-a", "")
        .await
        .unwrap();

    coordinator
        .handle_event(VolumeEvent::Arrival(volume_at("card-c", mount)))
        .await
        .unwrap();

    assert_eq!(deps.emitter.detected.lock().unwrap().len(), 1);
    assert!(deps.scan_trigger.triggered.lock().unwrap().is_empty());
    assert!(!folder_path(&pool, folder_id).await.starts_with(mount));

    coordinator
        .handle_event(VolumeEvent::Arrival(volume_at("card-a", mount)))
        .await
        .unwrap();
    assert_eq!(
        folder_path(&pool, folder_id).await,
        crate::media::paths::normalize_path_lexical(std::path::Path::new(mount))
    );
}

#[tokio::test]
async fn a_folder_on_a_volume_mounted_inside_the_arrived_one_keeps_its_path() {
    let (outer, inner) = if cfg!(windows) {
        ("E:\\", "E:\\inner")
    } else {
        ("/mnt/outer", "/mnt/outer/inner")
    };
    let pool = test_pool().await;
    let active = ActiveRemovableVolumes::new();
    active.insert(volume_at("inner", inner));
    let coordinator = TestCoordinatorDeps::default()
        .coordinator(pool.clone())
        .with_active_volumes(active);
    let folder_id = crate::db::add_folder(&pool, inner, None).await.unwrap();
    crate::db::bind_removable_folder(&pool, folder_id, "inner", "")
        .await
        .unwrap();

    coordinator
        .handle_event(VolumeEvent::Arrival(volume_at("outer", outer)))
        .await
        .unwrap();
    assert_eq!(
        folder_path(&pool, folder_id).await,
        std::path::PathBuf::from(inner)
    );
}

#[tokio::test]
async fn an_existing_unbound_folder_is_bound_when_its_volume_arrives() {
    let mount = std::env::temp_dir().join(format!("lymic-mount-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(mount.join("DCIM")).unwrap();
    let pool = test_pool().await;
    let deps = TestCoordinatorDeps::default();
    let coordinator = deps.coordinator(pool.clone());
    let mut folder_ids = Vec::new();
    for name in ["DCIM", "missing"] {
        let path = mount.join(name).to_string_lossy().to_string();
        folder_ids.push(crate::db::add_folder(&pool, &path, None).await.unwrap());
    }

    let volume = volume_at("card-a", &mount.to_string_lossy());
    let result = coordinator.handle_event(VolumeEvent::Arrival(volume)).await;
    std::fs::remove_dir_all(&mount).unwrap();
    result.unwrap();

    let bound = crate::db::get_removable_folder_binding(&pool, folder_ids[0])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bound.volume_id, "card-a");
    assert_eq!(bound.relative_path, "DCIM");
    assert!(
        crate::db::get_removable_folder_binding(&pool, folder_ids[1])
            .await
            .unwrap()
            .is_none()
    );
    assert!(deps.emitter.detected.lock().unwrap().is_empty());
    assert_eq!(deps.emitter.remounted.lock().unwrap().len(), 1);
}
