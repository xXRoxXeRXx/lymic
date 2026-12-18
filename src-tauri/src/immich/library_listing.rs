//! Lists Remote Assets for the Virtual Library projection (ADR-0003).
//!
//! The projection needs fields the timeline views never read: the original file name, the
//! local capture time and the file size. They come from Immich's flat metadata search, the
//! same endpoint the Album Timeline uses (ADR-0006).

use super::client::ImmichClient;
use super::ids::{AlbumId, RemoteAssetId};
use super::remote_failure::{send_bounded, send_bounded_allowing, RemoteFailure};
use super::response::{non_empty, read_response_body_limited, MAX_SUCCESS_RESPONSE_BYTES};
use super::timeline::TimelineBucket;
use chrono::{DateTime, SecondsFormat, Utc};
use futures::{stream, StreamExt, TryStreamExt};
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

const PAGE_SIZE: u64 = 1_000;
/// How long one listing request may take before Explorer is told Immich is not answering.
const LISTING_TIMEOUT: Duration = Duration::from_secs(30);
/// 1000 items with EXIF exceed the default 1 MiB response cap.
const MAX_PAGE_BYTES: usize = 32 * 1024 * 1024;

/// A Remote Asset as the Virtual Library sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LibraryAsset {
    pub id: RemoteAssetId,
    pub original_file_name: Option<String>,
    /// Immich's `localDateTime`: the capture's wall-clock time with a nominal `Z`. Its components
    /// are the local time; the offset is not meaningful. `None` when Immich has no capture time.
    pub local_date_time: Option<String>,
    pub file_created_at: Option<String>,
    pub file_modified_at: Option<String>,
    pub file_size: Option<u64>,
    /// Immich's `livePhotoVideoId`: set on the still of a Live Photo, naming the separate video
    /// asset (hidden from the timeline) that completes the pair.
    pub live_photo_video_id: Option<RemoteAssetId>,
}

/// An Album as the Virtual Library sees it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryAlbum {
    pub id: AlbumId,
    pub album_name: String,
}

/// The video half of a Live Photo, as far as the projection needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LivePhotoVideo {
    pub original_file_name: Option<String>,
    pub file_size: Option<u64>,
}

/// How many Live Photo videos are looked up at once.
const VIDEO_LOOKUP_CONCURRENCY: usize = 8;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchItem {
    id: String,
    original_file_name: Option<String>,
    local_date_time: Option<String>,
    file_created_at: Option<String>,
    file_modified_at: Option<String>,
    visibility: Option<String>,
    live_photo_video_id: Option<String>,
    #[serde(default)]
    is_trashed: bool,
    exif_info: Option<ExifInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExifInfo {
    file_size_in_byte: Option<u64>,
}

#[derive(Deserialize)]
struct SearchPage {
    assets: SearchPageAssets,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchPageAssets {
    items: Vec<SearchItem>,
    #[serde(default)]
    next_cursor: Option<String>,
    #[serde(default, deserialize_with = "super::timeline::deserialize_next_page")]
    next_page: Option<u64>,
}

impl ImmichClient {
    /// The months of the Photo Timeline with their asset counts: Immich's `timeline/buckets` with
    /// `visibility=timeline`, which leaves out Archived Assets, locked-folder assets and Live
    /// Photo videos (#242). One small response however many assets the Library holds, so the year
    /// and month directories of `All Photos` need no asset at all. Immich buckets by local
    /// capture time, like the projection.
    pub(crate) async fn list_photo_timeline_months(
        &self,
    ) -> Result<Vec<TimelineBucket>, RemoteFailure> {
        let response = send_bounded(
            self.request(Method::GET, "timeline/buckets")
                .query(&[("size", "MONTH"), ("visibility", "timeline")]),
            "Failed to fetch timeline buckets",
            LISTING_TIMEOUT,
        )
        .await?;
        let body = read_response_body_limited(response, MAX_SUCCESS_RESPONSE_BYTES)
            .await
            .map_err(RemoteFailure::unavailable)?;
        let mut buckets: Vec<TimelineBucket> = serde_json::from_slice(&body).map_err(|error| {
            RemoteFailure::rejected(format!("Invalid timeline buckets response: {error}"))
        })?;
        buckets.sort_by(|a, b| b.time_bucket.cmp(&a.time_bucket));
        Ok(buckets)
    }

    /// The Photo Timeline assets whose `fileCreatedAt` (UTC) lies in `[after, before]`, paginated.
    /// Immich's `takenAfter` and `takenBefore` bound that UTC instant, not the local capture time
    /// the projection files assets by, so the caller widens the window by the largest UTC offset
    /// and drops what falls outside its local month. Trashed Assets are excluded by the search
    /// default and dropped again here, so a server that leaks one cannot make it appear in the
    /// Virtual Library.
    pub(crate) async fn list_photo_timeline_assets_created_between(
        &self,
        after: DateTime<Utc>,
        before: DateTime<Utc>,
    ) -> Result<Vec<LibraryAsset>, RemoteFailure> {
        let after_iso = after.to_rfc3339_opts(SecondsFormat::Millis, true);
        let before_iso = before.to_rfc3339_opts(SecondsFormat::Millis, true);
        let structured_filter = json!({
            "visibility": { "eq": "timeline" },
            "takenAt": { "gte": after_iso, "lte": before_iso },
            "trashedAt": { "eq": null },
        });
        let legacy_filter = json!({
            "visibility": "timeline",
            "takenAfter": after_iso,
            "takenBefore": before_iso,
        });
        self.search_library_assets(structured_filter, legacy_filter, true, &|_| true)
            .await
    }

    /// The Photo Timeline assets `keep` accepts, found by paging through the whole timeline and
    /// holding on to nothing else: memory stays proportional to the result and one page, but the
    /// work is a full pass. Only for what Immich cannot filter on, such as a missing capture time.
    pub(crate) async fn find_photo_timeline_assets(
        &self,
        keep: &(dyn Fn(&LibraryAsset) -> bool + Sync),
    ) -> Result<Vec<LibraryAsset>, RemoteFailure> {
        self.search_library_assets(
            json!({ "visibility": { "eq": "timeline" }, "trashedAt": { "eq": null } }),
            json!({ "visibility": "timeline" }),
            true,
            keep,
        )
        .await
    }

    /// Every Remote Asset Immich returns for the Album: Archived Assets included, Trashed ones
    /// never (the search default, enforced again here).
    pub(crate) async fn list_album_assets(
        &self,
        album_id: &AlbumId,
    ) -> Result<Vec<LibraryAsset>, RemoteFailure> {
        self.search_library_assets(
            json!({ "albumIds": { "any": [album_id] }, "trashedAt": { "eq": null } }),
            json!({ "albumIds": [album_id] }),
            false,
            &|_| true,
        )
        .await
    }

    /// The Albums the user owns plus the Albums shared with the user, each once, in Immich's
    /// order. `GET /albums` alone lists only the Albums the user owns; the Albums shared with the
    /// user come with `shared=true`, which Immich's own web client requests as well.
    pub(crate) async fn list_library_albums(&self) -> Result<Vec<LibraryAlbum>, RemoteFailure> {
        let mut albums = self.fetch_library_albums(false).await?;
        for album in self.fetch_library_albums(true).await? {
            if !albums.iter().any(|known| known.id == album.id) {
                albums.push(album);
            }
        }
        Ok(albums)
    }

    async fn fetch_library_albums(&self, shared: bool) -> Result<Vec<LibraryAlbum>, RemoteFailure> {
        let mut request = self.request(Method::GET, "albums");
        if shared {
            request = request.query(&[("shared", "true")]);
        }
        let response =
            send_bounded(request, "Failed to list library albums", LISTING_TIMEOUT).await?;
        let body = read_response_body_limited(response, MAX_SUCCESS_RESPONSE_BYTES)
            .await
            .map_err(RemoteFailure::unavailable)?;
        serde_json::from_slice(&body).map_err(|error| {
            RemoteFailure::rejected(format!("Invalid library albums response: {error}"))
        })
    }

    /// The video halves of the Live Photos among `assets`, by video id. Immich lists the video as
    /// an asset of its own that no timeline search returns, so each one is looked up. A video
    /// that no longer exists (404) is left out, which leaves its still to be projected alone.
    /// Any other failed lookup (timeout, 5xx, 401) fails the whole listing: leaving the video out
    /// would make a listing that is only partial look complete, and reconciliation removes the
    /// placeholders a complete listing no longer shows (an outage must not delete anything).
    pub(crate) async fn list_live_photo_videos(
        &self,
        assets: &[LibraryAsset],
    ) -> Result<HashMap<RemoteAssetId, LivePhotoVideo>, RemoteFailure> {
        // Owned ids, so the lookups do not borrow from the listing: a borrowing closure makes
        // this future impossible to prove `Send`, which the Windows adapter needs.
        let ids: BTreeSet<RemoteAssetId> = assets
            .iter()
            .filter_map(|asset| asset.live_photo_video_id.clone())
            .collect();
        stream::iter(ids)
            .map(|id| async move {
                let Some(details) = self
                    .find_asset_details(id.as_str(), LISTING_TIMEOUT)
                    .await?
                else {
                    return Ok(None);
                };
                let video = LivePhotoVideo {
                    original_file_name: details.original_file_name,
                    file_size: details.file_size,
                };
                Ok(Some((id, video)))
            })
            .buffer_unordered(VIDEO_LOOKUP_CONCURRENCY)
            .try_fold(HashMap::new(), |mut videos, found| async move {
                if let Some((id, video)) = found {
                    videos.insert(id, video);
                }
                Ok(videos)
            })
            .await
    }

    /// Pages through the metadata search until the result is complete, one page of at most
    /// `PAGE_SIZE` assets at a time. Prefers Immich 3.2+'s structured `filter` + `orderBy` +
    /// `cursor` and falls back to the deprecated flat filter + `order` + `page` when an older
    /// server rejects the structured query with 400. `timeline_only` drops what is not in the
    /// Photo Timeline (Archived, hidden); Trashed Assets are always dropped; `keep` drops the
    /// rest of each page before the next one is requested.
    async fn search_library_assets(
        &self,
        structured_filter: serde_json::Value,
        legacy_filter: serde_json::Value,
        timeline_only: bool,
        keep: &(dyn Fn(&LibraryAsset) -> bool + Sync),
    ) -> Result<Vec<LibraryAsset>, RemoteFailure> {
        let mut pager = super::timeline::MetadataSearchPager::new();
        let mut use_structured = true;
        let mut assets = Vec::new();
        loop {
            let mut body = if use_structured {
                json!({
                    "filter": structured_filter,
                    "orderBy": { "field": "fileCreatedAt", "direction": "desc" },
                    "withExif": true,
                    "size": PAGE_SIZE,
                })
            } else {
                let mut legacy = legacy_filter.clone();
                legacy["order"] = "desc".into();
                legacy["withExif"] = true.into();
                legacy["size"] = PAGE_SIZE.into();
                legacy
            };
            pager.apply_to_body(&mut body);
            let response = if use_structured && pager.is_first() {
                let response = send_bounded_allowing(
                    self.request(Method::POST, "search/metadata").json(&body),
                    "Failed to list library assets",
                    LISTING_TIMEOUT,
                    &[StatusCode::BAD_REQUEST],
                )
                .await?;
                if response.status() == StatusCode::BAD_REQUEST {
                    use_structured = false;
                    continue;
                }
                response
            } else {
                send_bounded(
                    self.request(Method::POST, "search/metadata").json(&body),
                    "Failed to list library assets",
                    LISTING_TIMEOUT,
                )
                .await?
            };
            let body = read_response_body_limited(response, MAX_PAGE_BYTES)
                .await
                .map_err(RemoteFailure::unavailable)?;
            let payload: SearchPage = serde_json::from_slice(&body).map_err(|error| {
                RemoteFailure::rejected(format!("Invalid library listing response: {error}"))
            })?;
            let page_is_empty = payload.assets.items.is_empty();
            assets.extend(
                payload
                    .assets
                    .items
                    .into_iter()
                    .filter_map(|item| library_asset(item, timeline_only))
                    .filter(|asset| keep(asset)),
            );
            match pager.advance(
                payload.assets.next_cursor,
                payload.assets.next_page,
                page_is_empty,
            ) {
                Ok(true) => {}
                Ok(false) => return Ok(assets),
                Err(()) => {
                    return Err(RemoteFailure::rejected(
                        "Invalid library listing pagination response",
                    ))
                }
            }
        }
    }
}

/// `None` for an item that must never be projected: Trashed, or, with `timeline_only`, not in
/// the Photo Timeline.
fn library_asset(item: SearchItem, timeline_only: bool) -> Option<LibraryAsset> {
    let in_timeline = item.visibility.as_deref().is_none_or(|v| v == "timeline");
    if item.is_trashed || (timeline_only && !in_timeline) {
        return None;
    }
    Some(LibraryAsset {
        id: RemoteAssetId::new(item.id),
        original_file_name: non_empty(item.original_file_name),
        local_date_time: non_empty(item.local_date_time),
        file_created_at: non_empty(item.file_created_at),
        file_modified_at: non_empty(item.file_modified_at),
        file_size: item.exif_info.and_then(|exif| exif.file_size_in_byte),
        live_photo_video_id: non_empty(item.live_photo_video_id).map(RemoteAssetId::new),
    })
}

#[cfg(test)]
mod tests {
    use crate::immich::ids::AlbumId;
    use crate::immich::test_support::{serve_pages, test_client};

    #[tokio::test]
    async fn list_album_assets_prefers_cursor_pagination_and_falls_back_to_page() {
        let (url, server) = serve_pages(vec![
            (
                "200 OK",
                r#"{"assets":{"items":[{"id":"a1","originalFileName":"a.jpg"}],"nextCursor":"c2","nextPage":"2"}}"#,
            ),
            (
                "200 OK",
                r#"{"assets":{"items":[{"id":"a2","originalFileName":"b.jpg"}],"nextCursor":null}}"#,
            ),
        ])
        .await;
        let assets = test_client(url, "test-key")
            .list_album_assets(&AlbumId::new("album-1"))
            .await
            .unwrap();
        let requests = server.await.unwrap();
        assert_eq!(assets.len(), 2);
        assert!(!requests[0].contains(r#""cursor""#));
        assert!(!requests[0].contains(r#""page""#));
        assert!(requests[1].contains(r#""cursor":"c2""#));
        assert!(!requests[1].contains(r#""page""#));

        let (url, server) = serve_pages(vec![
            (
                "200 OK",
                r#"{"assets":{"items":[{"id":"a1","originalFileName":"a.jpg"}],"nextPage":"2"}}"#,
            ),
            (
                "200 OK",
                r#"{"assets":{"items":[{"id":"a2","originalFileName":"b.jpg"}],"nextPage":null}}"#,
            ),
        ])
        .await;
        let assets = test_client(url, "test-key")
            .list_album_assets(&AlbumId::new("album-1"))
            .await
            .unwrap();
        let requests = server.await.unwrap();
        assert_eq!(assets.len(), 2);
        assert!(!requests[0].contains(r#""page""#));
        assert!(requests[1].contains(r#""page":2"#));

        let (url, server) = serve_pages(vec![
            (
                "400 Bad Request",
                r#"{"message":"property filter should not exist"}"#,
            ),
            (
                "200 OK",
                r#"{"assets":{"items":[{"id":"a1","originalFileName":"a.jpg"}],"nextPage":"2"}}"#,
            ),
            (
                "200 OK",
                r#"{"assets":{"items":[{"id":"a2","originalFileName":"b.jpg"}],"nextPage":null}}"#,
            ),
        ])
        .await;
        let assets = test_client(url, "test-key")
            .list_album_assets(&AlbumId::new("album-1"))
            .await
            .unwrap();
        let requests = server.await.unwrap();
        assert_eq!(assets.len(), 2);
        assert_eq!(requests.len(), 3);
        assert!(requests[0].contains(r#""filter""#));
        assert!(requests[1].contains(r#""albumIds":["album-1"]"#));
        assert!(!requests[1].contains(r#""filter""#));
        assert!(requests[2].contains(r#""page":2"#));
    }
}
