use std::path::PathBuf;

use tauri_plugin_dialog::DialogExt;

use crate::immich::{
    AlbumTimeline, AssetDetails, AssetVisibility, AssetVisibilityResult, FilteredTimeline,
    ImmichSession, PlaceTimeline, RemoteAssetId, TimelineAsset, TimelineBucket, TrashMoveResult,
    TrashRestoreResult,
};

#[tauri::command]
pub(crate) async fn get_asset_details(asset_id: String) -> Result<AssetDetails, String> {
    ImmichSession::with_stored_credentials(|client| async move {
        client.get_asset_details(&asset_id).await
    })
    .await
}

#[tauri::command]
pub(crate) async fn set_asset_favorite(asset_id: String, is_favorite: bool) -> Result<(), String> {
    ImmichSession::with_stored_credentials(|client| async move {
        client.set_asset_favorite(&asset_id, is_favorite).await
    })
    .await
}

#[tauri::command]
pub(crate) async fn download_asset(
    window: tauri::WebviewWindow,
    asset_id: String,
) -> Result<bool, String> {
    let session = ImmichSession::from_stored_credentials()?;
    download_asset_with(&session, asset_id, |suggested_file_name| {
        choose_download_destination(&window, suggested_file_name)
    })
    .await
}

/// Opens the native save dialog. Download destinations come only from here, never from the
/// WebView, so a compromised frontend cannot choose where a file is written.
fn choose_download_destination(
    window: &tauri::WebviewWindow,
    suggested_file_name: &str,
) -> Result<Option<PathBuf>, String> {
    let Some(destination) = window
        .dialog()
        .file()
        .set_parent(window)
        .set_file_name(suggested_file_name)
        .blocking_save_file()
    else {
        return Ok(None);
    };
    destination
        .as_path()
        .map(|path| Some(path.to_path_buf()))
        .ok_or_else(|| "Selected download destination is not a local path".to_string())
}

/// The save dialog can stay open for any time, so a Download must not go on with the account of a
/// user who signed out meanwhile.
fn ensure_still_signed_in(session: &ImmichSession) -> Result<(), String> {
    if session.is_current() {
        Ok(())
    } else {
        Err("Not authenticated".to_string())
    }
}

/// Offers the asset's original filename to `choose_destination` (which returns `None` when the
/// user cancels) and saves the original there. Returns whether a file was saved.
async fn download_asset_with(
    session: &ImmichSession,
    asset_id: String,
    choose_destination: impl FnOnce(&str) -> Result<Option<PathBuf>, String>,
) -> Result<bool, String> {
    let details = session
        .run(|client| {
            let asset_id = asset_id.clone();
            async move { client.get_asset_details(&asset_id).await }
        })
        .await?;
    let file_name = details
        .original_file_name
        .ok_or_else(|| "Original file name is unavailable".to_string())?;
    let Some(destination_path) = choose_destination(&file_name)? else {
        return Ok(false);
    };
    ensure_still_signed_in(session)?;
    session
        .run(|client| async move { client.download_asset(&asset_id, &destination_path).await })
        .await?;
    Ok(true)
}

#[tauri::command]
pub(crate) async fn download_archive(
    window: tauri::WebviewWindow,
    asset_ids: Vec<String>,
) -> Result<(), String> {
    let session = ImmichSession::from_stored_credentials()?;
    download_archive_with(&session, asset_ids, |suggested_file_name| {
        choose_download_destination(&window, suggested_file_name)
    })
    .await
}

/// Prepares Immich's archive, offers its suggested filename to `choose_destination`
/// (which returns `None` when the user cancels), and saves it there.
async fn download_archive_with(
    session: &ImmichSession,
    asset_ids: Vec<String>,
    choose_destination: impl FnOnce(&str) -> Result<Option<PathBuf>, String>,
) -> Result<(), String> {
    let archive = session
        .run(|client| async move { client.prepare_archive_download(&asset_ids).await })
        .await?;
    let Some(destination_path) = choose_destination(archive.suggested_file_name())? else {
        return Ok(());
    };
    ensure_still_signed_in(session)?;
    session.save_archive(archive, &destination_path).await
}

/// Turns the IDs a command received into Remote Asset IDs: at least one, each trimmed and non-empty.
fn remote_asset_ids(asset_ids: &[String]) -> Result<Vec<RemoteAssetId>, String> {
    if asset_ids.is_empty() {
        return Err("At least one asset ID is required".to_string());
    }
    asset_ids
        .iter()
        .map(|asset_id| {
            let asset_id = asset_id.trim();
            if asset_id.is_empty() {
                Err("Asset ID cannot be empty".to_string())
            } else {
                Ok(RemoteAssetId::new(asset_id))
            }
        })
        .collect()
}

/// Restores Trashed Assets to the Immich Library. Together with `trash_assets` the only write to the Immich trash.
#[tauri::command]
pub(crate) async fn restore_trashed_assets(
    asset_ids: Vec<String>,
) -> Result<TrashRestoreResult, String> {
    let asset_ids = remote_asset_ids(&asset_ids)?;
    ImmichSession::with_stored_credentials(|client| async move {
        client.restore_trashed_assets(&asset_ids).await
    })
    .await
}

/// Moves Remote Assets to the Immich trash (a soft delete, never permanent; ADR-0011) and returns
/// the IDs Immich confirmed as moved. Every requested asset not listed is still in the library.
/// When the per-asset fallback was aborted after some assets were moved, the result also carries the
/// credential-free `failureCode`; a failure before any asset was moved is an error code.
#[tauri::command]
pub(crate) async fn trash_assets(asset_ids: Vec<String>) -> Result<TrashMoveResult, String> {
    let asset_ids = remote_asset_ids(&asset_ids)?;
    ImmichSession::with_stored_credentials(
        |client| async move { client.trash_assets(&asset_ids).await },
    )
    .await
}

/// Archives or Unarchives Remote Assets. `visibility` accepts only `archive` and `timeline`, so
/// Lymic can never write `locked` or `hidden`.
#[tauri::command]
pub(crate) async fn set_assets_visibility(
    asset_ids: Vec<String>,
    visibility: AssetVisibility,
) -> Result<AssetVisibilityResult, String> {
    let asset_ids = remote_asset_ids(&asset_ids)?;
    ImmichSession::with_stored_credentials(|client| async move {
        client.set_assets_visibility(&asset_ids, visibility).await
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_album_timeline(album_id: String) -> Result<AlbumTimeline, String> {
    ImmichSession::with_stored_credentials(|client| async move {
        client.get_album_timeline(&album_id).await
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_place_timeline(city: String) -> Result<PlaceTimeline, String> {
    ImmichSession::with_stored_credentials(|client| async move {
        client.get_place_timeline(&city).await
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_timeline_buckets() -> Result<Vec<TimelineBucket>, String> {
    ImmichSession::with_stored_credentials(
        |client| async move { client.get_timeline_buckets().await },
    )
    .await
}

#[tauri::command]
pub(crate) async fn get_timeline_bucket_assets(
    time_bucket: String,
) -> Result<Vec<TimelineAsset>, String> {
    ImmichSession::with_stored_credentials(|client| async move {
        client.get_timeline_bucket_assets(&time_bucket).await
    })
    .await
}

/// Timeline buckets of a Filtered Timeline (`timeline`: `"favorites"`, `"archive"` or `"trash"`).
#[tauri::command]
pub(crate) async fn get_filtered_timeline_buckets(
    timeline: FilteredTimeline,
) -> Result<Vec<TimelineBucket>, String> {
    ImmichSession::with_stored_credentials(|client| async move {
        client.get_filtered_timeline_buckets(timeline).await
    })
    .await
}

/// The assets of one bucket of a Filtered Timeline.
#[tauri::command]
pub(crate) async fn get_filtered_timeline_bucket_assets(
    timeline: FilteredTimeline,
    time_bucket: String,
) -> Result<Vec<TimelineAsset>, String> {
    ImmichSession::with_stored_credentials(|client| async move {
        client
            .get_filtered_timeline_bucket_assets(timeline, &time_bucket)
            .await
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_person_timeline_buckets(
    person_id: String,
) -> Result<Vec<TimelineBucket>, String> {
    ImmichSession::with_stored_credentials(|client| async move {
        client.get_person_timeline_buckets(&person_id).await
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_person_timeline_bucket_assets(
    person_id: String,
    time_bucket: String,
) -> Result<Vec<TimelineAsset>, String> {
    ImmichSession::with_stored_credentials(|client| async move {
        client
            .get_person_timeline_bucket_assets(&person_id, &time_bucket)
            .await
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_tag_timeline_buckets(
    tag_id: String,
) -> Result<Vec<TimelineBucket>, String> {
    ImmichSession::with_stored_credentials(|client| async move {
        client.get_tag_timeline_buckets(&tag_id).await
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_tag_timeline_bucket_assets(
    tag_id: String,
    time_bucket: String,
) -> Result<Vec<TimelineAsset>, String> {
    ImmichSession::with_stored_credentials(|client| async move {
        client
            .get_tag_timeline_bucket_assets(&tag_id, &time_bucket)
            .await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthConfig;
    use std::cell::RefCell;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn temporary_destination() -> PathBuf {
        std::env::temp_dir().join(format!("lymic-archive-{}.zip", uuid::Uuid::new_v4()))
    }

    /// Serves one archive response: `declared_length` bytes promised, `body` actually sent.
    async fn serve_archive(declared_length: usize, body: &'static [u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0; 4096];
            let _ = stream.read(&mut buffer).await.unwrap();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Disposition: attachment; filename=\"photos.zip\"\r\nContent-Length: {declared_length}\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(body).await.unwrap();
        });
        format!("http://{address}")
    }

    async fn serve_asset(file_name: &'static str) -> crate::immich::test_support::RoutedServer {
        crate::immich::test_support::serve_routes(move |request| {
            let body = if request.target.ends_with("/original") {
                "original".to_string()
            } else {
                serde_json::json!({ "originalFileName": file_name }).to_string()
            };
            ("200 OK".to_string(), body)
        })
        .await
    }

    #[tokio::test]
    async fn offers_the_sanitized_original_filename_and_saves_the_asset_there() {
        let server = serve_asset("../../Startup/IMG_1.jpg").await;
        let session =
            ImmichSession::from_credentials(AuthConfig::test_fixture(&server.url)).unwrap();
        let destination = temporary_destination();
        let offered = RefCell::new(None);

        let saved = download_asset_with(&session, "asset-1".to_string(), |name| {
            *offered.borrow_mut() = Some(name.to_string());
            Ok(Some(destination.clone()))
        })
        .await
        .unwrap();

        assert!(saved);
        assert_eq!(offered.borrow().as_deref(), Some("IMG_1.jpg"));
        assert_eq!(std::fs::read(&destination).unwrap(), b"original");
        std::fs::remove_file(&destination).unwrap();
    }

    #[tokio::test]
    async fn a_cancelled_asset_download_reports_it_and_never_requests_the_original() {
        let server = serve_asset("IMG_1.jpg").await;
        let session =
            ImmichSession::from_credentials(AuthConfig::test_fixture(&server.url)).unwrap();

        let result = download_asset_with(&session, "asset-1".to_string(), |_| Ok(None)).await;

        assert_eq!(result, Ok(false));
        assert!(server
            .requests()
            .iter()
            .all(|request| !request.target.ends_with("/original")));
    }

    #[tokio::test]
    async fn signing_out_during_the_save_dialog_stops_an_asset_download() {
        let server = serve_asset("IMG_1.jpg").await;
        let session = ImmichSession::from_credentials(AuthConfig::test_fixture(&server.url))
            .unwrap()
            .signed_out();
        let destination = temporary_destination();

        let result = download_asset_with(&session, "asset-1".to_string(), |_| {
            Ok(Some(destination.clone()))
        })
        .await;

        assert_eq!(result, Err("Not authenticated".to_string()));
        assert!(!destination.exists());
        assert!(server
            .requests()
            .iter()
            .all(|request| !request.target.ends_with("/original")));
    }

    #[tokio::test]
    async fn signing_out_during_the_save_dialog_stops_an_archive_download() {
        let config = AuthConfig::test_fixture(&serve_archive(7, b"archive").await);
        let session = ImmichSession::from_credentials(config)
            .unwrap()
            .signed_out();
        let destination = temporary_destination();

        let result = download_archive_with(&session, vec!["asset-1".to_string()], |_| {
            Ok(Some(destination.clone()))
        })
        .await;

        assert_eq!(result, Err("Not authenticated".to_string()));
        assert!(!destination.exists());
    }

    #[tokio::test]
    async fn an_asset_without_a_filename_never_asks_for_a_destination() {
        let server = serve_asset("").await;
        let session =
            ImmichSession::from_credentials(AuthConfig::test_fixture(&server.url)).unwrap();

        let error = download_asset_with(&session, "asset-1".to_string(), |_| {
            panic!("must not ask for a destination")
        })
        .await
        .unwrap_err();

        assert_eq!(error, "Original file name is unavailable");
    }

    #[tokio::test]
    async fn offers_the_filename_immich_suggests_and_saves_the_archive_there() {
        let config = AuthConfig::test_fixture(&serve_archive(7, b"archive").await);
        let session = ImmichSession::from_credentials(config).unwrap();
        let destination = temporary_destination();
        let offered = RefCell::new(None);

        download_archive_with(&session, vec!["asset-1".to_string()], |name| {
            *offered.borrow_mut() = Some(name.to_string());
            Ok(Some(destination.clone()))
        })
        .await
        .unwrap();

        assert_eq!(offered.borrow().as_deref(), Some("photos.zip"));
        assert_eq!(std::fs::read(&destination).unwrap(), b"archive");
        std::fs::remove_file(&destination).unwrap();
    }

    #[tokio::test]
    async fn a_cancelled_destination_chooser_ends_download_without_saving() {
        let config = AuthConfig::test_fixture(&serve_archive(7, b"archive").await);
        let session = ImmichSession::from_credentials(config).unwrap();

        let result =
            download_archive_with(&session, vec!["asset-1".to_string()], |_| Ok(None)).await;

        assert_eq!(result, Ok(()));
    }

    #[tokio::test]
    async fn a_destination_chooser_error_is_returned_unchanged() {
        let config = AuthConfig::test_fixture(&serve_archive(7, b"archive").await);
        let session = ImmichSession::from_credentials(config).unwrap();

        let error = download_archive_with(&session, vec!["asset-1".to_string()], |_| {
            Err("Selected download destination is not a local path".to_string())
        })
        .await
        .unwrap_err();

        assert_eq!(error, "Selected download destination is not a local path");
    }

    #[tokio::test]
    async fn a_prepare_failure_is_credential_free_and_never_asks_for_a_destination() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let config = AuthConfig::test_fixture(&format!("http://{address}"));
        let session = ImmichSession::from_credentials(config.clone()).unwrap();
        let asked = RefCell::new(false);

        let error = download_archive_with(&session, vec!["asset-1".to_string()], |_| {
            *asked.borrow_mut() = true;
            Ok(None)
        })
        .await
        .unwrap_err();

        assert!(error.starts_with("Failed to download archive"), "{error}");
        config.assert_credential_free(&error);
        assert!(!*asked.borrow());
    }

    #[tokio::test]
    async fn a_save_failure_is_credential_free_and_leaves_no_file() {
        let config = AuthConfig::test_fixture(&serve_archive(100, b"short").await);
        let session = ImmichSession::from_credentials(config.clone()).unwrap();
        let destination = temporary_destination();

        let error = download_archive_with(&session, vec!["asset-1".to_string()], |_| {
            Ok(Some(destination.clone()))
        })
        .await
        .unwrap_err();

        assert!(error.starts_with("Failed to download archive"), "{error}");
        config.assert_credential_free(&error);
        assert!(!destination.exists());
    }
}
