use super::bulk_check::DuplicateRemoteAsset;
use super::client::ImmichClient;
use super::response::{
    read_response_body_limited, send_checked, send_checked_as, MAX_SUCCESS_RESPONSE_BYTES,
};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Album {
    pub id: super::ids::AlbumId,
    pub album_name: String,
}

/// Read-only display data returned by Immich's album catalogue endpoint.
///
/// This intentionally stays separate from `Album`: Target Album selection only
/// needs an id and name, while the catalogue must retain Immich's response
/// order and presentation metadata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AlbumCatalogueItem {
    pub id: super::ids::AlbumId,
    pub album_name: String,
    pub album_thumbnail_asset_id: Option<String>,
    pub asset_count: u64,
    #[serde(alias = "shared")]
    pub is_shared: bool,
    pub order: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AlbumAssignmentResult {
    pub succeeded: usize,
    pub failed: usize,
}

#[derive(Deserialize)]
struct AlbumAssetAssignmentResponse {
    id: String,
    success: bool,
}

impl ImmichClient {
    pub async fn get_album_catalogue(&self) -> Result<Vec<AlbumCatalogueItem>, String> {
        let response = send_checked(
            self.request(Method::GET, "albums"),
            "Failed to fetch album catalogue",
        )
        .await?;

        let body = read_response_body_limited(response, MAX_SUCCESS_RESPONSE_BYTES).await?;
        serde_json::from_slice(&body)
            .map_err(|error| format!("Invalid album catalogue response: {}", error))
    }

    pub async fn get_albums(&self) -> Result<Vec<Album>, String> {
        // Keep Target Album selection on its established id/name-only contract.
        // The read-only browse catalogue deliberately uses a separate request so
        // its Immich order and display metadata cannot change synchronization UI.
        let response = send_checked(
            self.request(Method::GET, "albums"),
            "Failed to fetch albums",
        )
        .await?;

        let body = read_response_body_limited(response, MAX_SUCCESS_RESPONSE_BYTES).await?;
        let mut albums: Vec<Album> = serde_json::from_slice(&body)
            .map_err(|error| format!("Invalid albums response: {}", error))?;

        albums.sort_by_key(|a| a.album_name.to_lowercase());
        Ok(albums)
    }

    pub async fn create_album(&self, album_name: &str) -> Result<Album, String> {
        let trimmed_name = album_name.trim();
        if trimmed_name.is_empty() {
            return Err("Album name cannot be empty".to_string());
        }

        let response = send_checked(
            self.request(Method::POST, "albums")
                .json(&json!({ "albumName": trimmed_name })),
            "Failed to create album",
        )
        .await?;

        let body = read_response_body_limited(response, MAX_SUCCESS_RESPONSE_BYTES).await?;
        serde_json::from_slice(&body)
            .map_err(|error| format!("Invalid create album response: {}", error))
    }

    pub async fn add_assets_to_album(
        &self,
        album_id: &super::ids::AlbumId,
        asset_ids: &[super::ids::RemoteAssetId],
    ) -> Result<(), String> {
        let result = self
            .add_assets_to_album_with_result(album_id, asset_ids)
            .await?;
        if result.failed > 0 {
            return Err("Immich rejected album assignment".to_string());
        }

        Ok(())
    }

    pub async fn add_assets_to_album_with_result(
        &self,
        album_id: &super::ids::AlbumId,
        asset_ids: &[super::ids::RemoteAssetId],
    ) -> Result<AlbumAssignmentResult, String> {
        Self::validate_path_segment(album_id.as_str(), "album ID")?;
        if asset_ids.is_empty() {
            return Ok(AlbumAssignmentResult {
                succeeded: 0,
                failed: 0,
            });
        }
        let requested_ids: HashSet<&str> = asset_ids.iter().map(|id| id.as_str()).collect();
        if requested_ids.len() != asset_ids.len() {
            return Err("Asset IDs for album assignment must be unique".to_string());
        }

        let endpoint = format!("albums/{}/assets", album_id);
        let response = send_checked(
            self.request(Method::PUT, &endpoint)
                .json(&json!({ "ids": asset_ids })),
            "Failed to assign assets to album",
        )
        .await?;

        let body = read_response_body_limited(response, MAX_SUCCESS_RESPONSE_BYTES).await?;
        let results: Vec<AlbumAssetAssignmentResponse> = serde_json::from_slice(&body)
            .map_err(|error| format!("Invalid album assignment response: {}", error))?;
        if results.len() != asset_ids.len() {
            return Err("Immich returned an incomplete album assignment response".to_string());
        }
        let returned_ids: HashSet<&str> = results.iter().map(|result| result.id.as_str()).collect();
        if returned_ids.len() != results.len() || returned_ids != requested_ids {
            return Err("Immich returned unexpected album assignment results".to_string());
        }

        let succeeded = results.iter().filter(|result| result.success).count();
        Ok(AlbumAssignmentResult {
            succeeded,
            failed: results.len() - succeeded,
        })
    }

    /// Finds the user's Remote Asset with this checksum, including Trashed Assets (ADR-0010).
    /// Prefers Immich 3.2+'s structured `filter` (which includes trashed assets when `trashedAt`
    /// is omitted) and falls back to the deprecated flat `checksum` + `withDeleted: true` payload
    /// when an older server rejects `filter` with 400.
    pub(crate) async fn search_asset_by_checksum(
        &self,
        checksum: &str,
    ) -> Result<Option<DuplicateRemoteAsset>, String> {
        let structured_body = json!({ "filter": { "checksum": { "eq": checksum } } });
        let response = self
            .request(Method::POST, "search/metadata")
            .json(&structured_body)
            .send()
            .await
            .map_err(|error| format!("Checksum search request failed: {error}"))?;
        let response = if response.status() == reqwest::StatusCode::BAD_REQUEST {
            send_checked_as(
                self.request(Method::POST, "search/metadata")
                    .json(&json!({ "checksum": checksum, "withDeleted": true })),
                "Checksum search request failed",
                "Checksum search failed",
            )
            .await?
        } else if !response.status().is_success() {
            return Err(format!(
                "Checksum search failed: {}",
                super::response::response_status_error(response).await?
            ));
        } else {
            response
        };

        let body = read_response_body_limited(response, MAX_SUCCESS_RESPONSE_BYTES).await?;
        let data: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|error| format!("Invalid checksum search response: {}", error))?;

        let items = if let Some(items) = data
            .get("assets")
            .and_then(|a| a.get("items"))
            .and_then(serde_json::Value::as_array)
        {
            items.as_slice()
        } else if let Some(items) = data.get("items").and_then(serde_json::Value::as_array) {
            items.as_slice()
        } else if let Some(arr) = data.as_array() {
            arr.as_slice()
        } else {
            &[]
        };

        let matches: Vec<DuplicateRemoteAsset> = items
            .iter()
            .filter_map(|item| {
                let id = item.get("id").and_then(serde_json::Value::as_str)?;
                Some(DuplicateRemoteAsset::new(
                    super::ids::RemoteAssetId::new(id),
                    item,
                ))
            })
            .collect();

        match matches.len() {
            0 => Ok(None),
            1 => Ok(matches.into_iter().next()),
            count => Err(format!(
                "Checksum '{}' matched {} assets remotely; cannot unambiguously resolve target album asset",
                checksum, count
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::immich::{AlbumId, RemoteAssetId};
    use reqwest::Client;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use url::Url;

    async fn read_http_request(stream: &mut tokio::net::TcpStream) -> String {
        let mut request = Vec::new();
        let mut chunk = [0; 4096];
        let header_end = loop {
            let read = stream.read(&mut chunk).await.unwrap();
            assert_ne!(read, 0, "mock server received an incomplete request");
            request.extend_from_slice(&chunk[..read]);
            if let Some(position) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                break position + 4;
            }
        };
        let headers = std::str::from_utf8(&request[..header_end]).unwrap();
        let content_length = headers
            .lines()
            .find_map(|line| {
                line.strip_prefix("content-length: ")
                    .or_else(|| line.strip_prefix("Content-Length: "))
            })
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or_default();
        while request.len() < header_end + content_length {
            let read = stream.read(&mut chunk).await.unwrap();
            assert_ne!(read, 0, "mock server received an incomplete request body");
            request.extend_from_slice(&chunk[..read]);
        }
        String::from_utf8_lossy(&request).to_string()
    }

    #[tokio::test]
    async fn get_albums_fetches_and_sorts_alphabetically() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await;
            assert!(req.starts_with("GET /api/albums HTTP/1.1"));
            assert!(req.contains("x-api-key: test-key"));
            let response = r#"[{"id":"2","albumName":"Zebra"},{"id":"1","albumName":"apple"},{"id":"3","albumName":"Banana"}]"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response.len(),
                        response
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });

        let client = ImmichClient {
            client: Client::new(),
            server_url: Url::parse(&format!("http://{address}/api/")).unwrap(),
            api_key: "test-key".to_string(),
        };

        let albums = client.get_albums().await.unwrap();
        assert_eq!(
            albums,
            vec![
                Album {
                    id: AlbumId::new("1"),
                    album_name: "apple".to_string(),
                },
                Album {
                    id: AlbumId::new("3"),
                    album_name: "Banana".to_string(),
                },
                Album {
                    id: AlbumId::new("2"),
                    album_name: "Zebra".to_string(),
                },
            ]
        );
    }

    #[tokio::test]
    async fn get_album_catalogue_preserves_immich_order_and_exposes_display_metadata() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await;
            assert!(req.starts_with("GET /api/albums HTTP/1.1"));
            let response = r#"[{"id":"shared","albumName":"Shared memories","albumThumbnailAssetId":"cover-1","assetCount":12,"shared":true,"order":"desc"},{"id":"empty","albumName":"Empty album","albumThumbnailAssetId":null,"assetCount":0,"shared":false,"order":"asc"}]"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response.len(),
                        response
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });

        let client = ImmichClient {
            client: Client::new(),
            server_url: Url::parse(&format!("http://{address}/api/")).unwrap(),
            api_key: "test-key".to_string(),
        };

        let albums = client.get_album_catalogue().await.unwrap();
        assert_eq!(albums[0].id, AlbumId::new("shared"));
        assert_eq!(
            albums[0].album_thumbnail_asset_id.as_deref(),
            Some("cover-1")
        );
        assert_eq!(albums[0].asset_count, 12);
        assert!(albums[0].is_shared);
        assert_eq!(albums[0].order.as_deref(), Some("desc"));
        assert_eq!(albums[1].id, AlbumId::new("empty"));
        assert_eq!(albums[1].album_thumbnail_asset_id, None);
        assert_eq!(albums[1].asset_count, 0);
        assert!(!albums[1].is_shared);
        let serialized = serde_json::to_string(&albums).unwrap();
        assert!(serialized.contains(r#""isShared":true"#));
        assert!(!serialized.contains("test-key"));
    }

    #[tokio::test]
    async fn create_album_sends_album_name_and_returns_created_album() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await;
            assert!(req.starts_with("POST /api/albums HTTP/1.1"));
            assert!(req.contains(r#"{"albumName":"Vacation"}"#));
            let response = r#"{"id":"new-album-id","albumName":"Vacation"}"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response.len(),
                        response
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });

        let client = ImmichClient {
            client: Client::new(),
            server_url: Url::parse(&format!("http://{address}/api/")).unwrap(),
            api_key: "test-key".to_string(),
        };

        let created = client.create_album("  Vacation  ").await.unwrap();
        assert_eq!(
            created,
            Album {
                id: AlbumId::new("new-album-id"),
                album_name: "Vacation".to_string(),
            }
        );
    }

    #[tokio::test]
    async fn create_album_rejects_empty_or_whitespace_name_locally() {
        let client = ImmichClient {
            client: Client::new(),
            server_url: Url::parse("http://127.0.0.1:9999/api/").unwrap(),
            api_key: "test-key".to_string(),
        };

        assert!(client.create_album("").await.is_err());
        assert!(client.create_album("   \t  ").await.is_err());
    }

    #[tokio::test]
    async fn add_assets_to_album_sends_ids_to_album_assets_endpoint() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await;
            assert!(req.starts_with("PUT /api/albums/album-123/assets HTTP/1.1"));
            assert!(req.contains(r#"{"ids":["asset-1","asset-2"]}"#));
            let response = r#"[{"id":"asset-1","success":true},{"id":"asset-2","success":true}]"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response.len(),
                        response
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });

        let client = ImmichClient {
            client: Client::new(),
            server_url: Url::parse(&format!("http://{address}/api/")).unwrap(),
            api_key: "test-key".to_string(),
        };

        let ids = vec![RemoteAssetId::new("asset-1"), RemoteAssetId::new("asset-2")];
        assert!(client
            .add_assets_to_album(&AlbumId::new("album-123"), &ids)
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn add_assets_to_album_rejects_unsuccessful_asset_results() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut stream).await;
            let response = r#"[{"id":"asset-1","success":false}]"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response.len(),
                        response
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });

        let client = ImmichClient {
            client: Client::new(),
            server_url: Url::parse(&format!("http://{address}/api/")).unwrap(),
            api_key: "test-key".to_string(),
        };

        let err = client
            .add_assets_to_album(&AlbumId::new("album-123"), &[RemoteAssetId::new("asset-1")])
            .await
            .unwrap_err();
        assert!(err.contains("Immich rejected album assignment"));
    }

    #[tokio::test]
    async fn add_assets_to_album_with_result_preserves_partial_success() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut stream).await;
            let response = r#"[{"id":"asset-1","success":true},{"id":"asset-2","success":false}]"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response.len(),
                        response
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });

        let client = ImmichClient {
            client: Client::new(),
            server_url: Url::parse(&format!("http://{address}/api/")).unwrap(),
            api_key: "test-key".to_string(),
        };

        let result = client
            .add_assets_to_album_with_result(
                &AlbumId::new("album-123"),
                &[RemoteAssetId::new("asset-1"), RemoteAssetId::new("asset-2")],
            )
            .await
            .unwrap();
        assert_eq!(
            result,
            AlbumAssignmentResult {
                succeeded: 1,
                failed: 1
            }
        );
    }

    #[tokio::test]
    async fn add_assets_to_album_rejects_unsafe_album_ids_before_requesting() {
        let client = ImmichClient {
            client: Client::new(),
            server_url: Url::parse("http://127.0.0.1:9999/api/").unwrap(),
            api_key: "test-key".to_string(),
        };
        let asset_ids = vec![RemoteAssetId::new("asset-1")];

        for album_id in [
            "",
            "   ",
            "../other",
            "album..id",
            "album/id",
            "album\\id",
            "album?x",
            "album#x",
            "album\tid",
        ] {
            assert_eq!(
                client
                    .add_assets_to_album(&AlbumId::new(album_id), &asset_ids)
                    .await
                    .unwrap_err(),
                "Invalid album ID for API path"
            );
        }
    }

    #[tokio::test]
    async fn add_assets_to_album_fails_loudly_on_server_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut stream).await;
            let response = r#"{"message":"Album not found"}"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response.len(),
                        response
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });

        let client = ImmichClient {
            client: Client::new(),
            server_url: Url::parse(&format!("http://{address}/api/")).unwrap(),
            api_key: "test-key".to_string(),
        };

        let ids = vec![RemoteAssetId::new("asset-1")];
        let err = client
            .add_assets_to_album(&AlbumId::new("deleted-album"), &ids)
            .await
            .unwrap_err();
        assert!(err.contains("Failed to assign assets to album"));
    }

    #[tokio::test]
    async fn search_asset_by_checksum_resolves_unique_asset_id() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut stream).await;
            assert!(req.starts_with("POST /api/search/metadata HTTP/1.1"));
            assert!(req.contains(r#""filter":{"checksum":{"eq":"sha1-hash"}}"#));
            let response = r#"{"assets":{"items":[{"id":"resolved-remote-id"}]}}"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response.len(),
                        response
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });

        let client = ImmichClient {
            client: Client::new(),
            server_url: Url::parse(&format!("http://{address}/api/")).unwrap(),
            api_key: "test-key".to_string(),
        };

        let resolved = client.search_asset_by_checksum("sha1-hash").await.unwrap();
        assert_eq!(
            resolved,
            Some(DuplicateRemoteAsset {
                id: RemoteAssetId::new("resolved-remote-id"),
                is_trashed: false,
            })
        );
    }

    #[tokio::test]
    async fn search_asset_by_checksum_rejects_ambiguous_matches() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut stream).await;
            let response = r#"{"assets":{"items":[{"id":"id-1"},{"id":"id-2"}]}}"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response.len(),
                        response
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });

        let client = ImmichClient {
            client: Client::new(),
            server_url: Url::parse(&format!("http://{address}/api/")).unwrap(),
            api_key: "test-key".to_string(),
        };

        let err = client
            .search_asset_by_checksum("sha1-hash")
            .await
            .unwrap_err();
        assert!(err.contains("cannot unambiguously resolve target album asset"));
    }

    #[tokio::test]
    async fn checksum_search_includes_and_reports_a_remote_asset_in_the_trash() {
        // Observed on Immich v3.4.1: a checksum search finds a trashed asset only with
        // `withDeleted: true`, and the item carries `isTrashed: true`.
        let (url, request) = crate::immich::test_support::serve_once(
            "200 OK",
            r#"{"assets":{"items":[{"id":"trashed-id","isTrashed":true}]}}"#,
        )
        .await;
        let client = crate::immich::test_support::test_client(url, "test-key");

        let found = client.search_asset_by_checksum("sha1-hash").await.unwrap();

        let request = request.await.unwrap();
        assert!(request.starts_with("POST /api/search/metadata HTTP/1.1"));
        assert!(request.contains(r#""filter":{"checksum":{"eq":"sha1-hash"}}"#));
        assert!(!request.contains("trashedAt"));
        assert_eq!(
            found,
            Some(DuplicateRemoteAsset {
                id: RemoteAssetId::new("trashed-id"),
                is_trashed: true,
            })
        );
    }

    #[tokio::test]
    async fn checksum_search_falls_back_to_flat_query_with_deleted_on_older_servers() {
        let (url, server) = crate::immich::test_support::serve_pages(vec![
            (
                "400 Bad Request",
                r#"{"message":"property filter should not exist"}"#,
            ),
            (
                "200 OK",
                r#"{"assets":{"items":[{"id":"trashed-id","isTrashed":true}]}}"#,
            ),
        ])
        .await;
        let client = crate::immich::test_support::test_client(url, "test-key");

        let found = client.search_asset_by_checksum("sha1-hash").await.unwrap();

        let requests = server.await.unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].contains(r#""filter":{"checksum":{"eq":"sha1-hash"}}"#));
        assert!(requests[1].contains(r#""withDeleted":true"#));
        assert!(requests[1].contains(r#""checksum":"sha1-hash""#));
        assert_eq!(
            found,
            Some(DuplicateRemoteAsset {
                id: RemoteAssetId::new("trashed-id"),
                is_trashed: true,
            })
        );
    }

    #[tokio::test]
    async fn checksum_search_reports_a_live_remote_asset_as_not_trashed() {
        let (url, _request) = crate::immich::test_support::serve_once(
            "200 OK",
            r#"{"assets":{"items":[{"id":"live-id","isTrashed":false}]}}"#,
        )
        .await;
        let client = crate::immich::test_support::test_client(url, "test-key");

        assert_eq!(
            client.search_asset_by_checksum("sha1-hash").await.unwrap(),
            Some(DuplicateRemoteAsset {
                id: RemoteAssetId::new("live-id"),
                is_trashed: false,
            })
        );
    }
}
