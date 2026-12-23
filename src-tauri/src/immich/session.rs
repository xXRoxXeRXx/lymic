use super::client::ArchiveDownload;
use super::ImmichClient;
use crate::auth::AuthConfig;
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

/// The client built for one set of stored credentials, reused while they are unchanged.
struct CachedSession {
    credentials: AuthConfig,
    client: Arc<ImmichClient>,
    account_id: String,
}

/// The cached client together with the sign-in generation it belongs to. Both change under one
/// lock, so credentials read before a sign-out can never be cached after it.
#[derive(Default)]
struct SessionCache {
    generation: u64,
    cached: Option<CachedSession>,
}

impl SessionCache {
    fn store(&mut self, generation: u64, session: CachedSession) {
        if generation == self.generation {
            self.cached = Some(session);
        }
    }

    fn clear(&mut self) {
        self.generation += 1;
        self.cached = None;
    }
}

fn session_cache() -> MutexGuard<'static, SessionCache> {
    static CACHE: LazyLock<Mutex<SessionCache>> = LazyLock::new(Mutex::default);
    CACHE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An authenticated Immich session obtained from the stored credentials.
///
/// Every error leaving the session is already credential-free, so callers never
/// redact (and cannot forget to).
pub(crate) struct ImmichSession {
    client: Arc<ImmichClient>,
    credentials: AuthConfig,
    account_id: String,
    generation: u64,
}

impl ImmichSession {
    pub(crate) fn from_stored_credentials() -> Result<Self, String> {
        Self::from_credentials_source(crate::auth::get_credentials)
    }

    /// Opens a session and runs one Immich operation on it, for callers that need no
    /// more than a single call.
    pub(crate) async fn with_stored_credentials<T, F, Fut>(operation: F) -> Result<T, String>
    where
        F: FnOnce(Arc<ImmichClient>) -> Fut,
        Fut: Future<Output = Result<T, String>>,
    {
        Self::from_stored_credentials()?.run(operation).await
    }

    /// The current sign-in generation. Take it before reading the credentials that are then
    /// passed to [`ImmichSession::from_credentials_read_at`].
    pub(crate) fn sign_in_generation() -> u64 {
        session_cache().generation
    }

    /// Opens a session for credentials the caller read itself, after taking `generation`.
    pub(crate) fn from_credentials_read_at(
        credentials: AuthConfig,
        generation: u64,
    ) -> Result<Self, String> {
        Self::open(Some(credentials), generation)
    }

    #[cfg(test)]
    pub(crate) fn from_credentials(credentials: AuthConfig) -> Result<Self, String> {
        Self::open(Some(credentials), Self::sign_in_generation())
    }

    /// Ends the sign-in generation after the stored credentials changed: forgets the cached
    /// client and makes every session already open report that it is no longer current.
    pub(crate) fn end_generation() {
        session_cache().clear();
    }

    /// Whether nobody signed out or in since this session's credentials were read.
    pub(crate) fn is_current(&self) -> bool {
        self.generation == Self::sign_in_generation()
    }

    /// This session as it looks after a sign-out, without ending the generation other tests share.
    #[cfg(test)]
    pub(crate) fn signed_out(mut self) -> Self {
        self.generation = u64::MAX;
        self
    }

    fn from_credentials_source(
        source: impl FnOnce() -> Result<Option<AuthConfig>, String>,
    ) -> Result<Self, String> {
        let generation = Self::sign_in_generation();
        Self::open(source()?, generation)
    }

    fn open(credentials: Option<AuthConfig>, generation: u64) -> Result<Self, String> {
        let credentials = credentials.ok_or_else(|| "Not authenticated".to_string())?;
        if let Some(cached) = session_cache().cached.as_ref() {
            if cached.credentials == credentials {
                return Ok(Self {
                    client: cached.client.clone(),
                    credentials,
                    account_id: cached.account_id.clone(),
                    generation,
                });
            }
        }
        let account_id = credentials.account_id();
        let client = Arc::new(
            ImmichClient::from_credentials(&credentials)
                .map_err(|error| credentials.redact(&error))?,
        );
        session_cache().store(
            generation,
            CachedSession {
                credentials: credentials.clone(),
                client: client.clone(),
                account_id: account_id.clone(),
            },
        );
        Ok(Self {
            client,
            credentials,
            account_id,
            generation,
        })
    }

    /// The authenticated client, for work that outlives a single `run` call
    /// (a Synchronization run). Its errors are not redacted by the session; pair
    /// it with [`ImmichSession::credentials`] where they can reach logs.
    pub(crate) fn client(&self) -> Arc<ImmichClient> {
        self.client.clone()
    }

    /// The credentials this session was opened for.
    pub(crate) fn credentials(&self) -> &AuthConfig {
        &self.credentials
    }

    /// Stable identity of the authenticated account, for per-account caches.
    pub(crate) fn account_id(&self) -> &str {
        &self.account_id
    }

    /// Runs an Immich operation and returns its error with credentials redacted.
    pub(crate) async fn run<T, F, Fut>(&self, operation: F) -> Result<T, String>
    where
        F: FnOnce(Arc<ImmichClient>) -> Fut,
        Fut: Future<Output = Result<T, String>>,
    {
        operation(self.client.clone())
            .await
            .map_err(|error| self.credentials.redact(&error))
    }

    /// Streams a prepared archive to `destination_path`, redacting errors like `run`.
    pub(crate) async fn save_archive(
        &self,
        archive: ArchiveDownload,
        destination_path: &Path,
    ) -> Result<(), String> {
        archive
            .save_to(destination_path)
            .await
            .map_err(|error| self.credentials.redact(&error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use uuid::Uuid;

    #[test]
    fn reports_not_authenticated_when_no_credentials_are_stored() {
        let error = ImmichSession::open(None, 0).err().unwrap();
        assert_eq!(error, "Not authenticated");
    }

    #[tokio::test]
    async fn errors_from_a_failing_server_never_contain_any_credential() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server_url = format!("http://{address}");
        let config = AuthConfig::test_fixture(&server_url);
        let body = format!(
            "denied for {} key=secret-api-key-123 id=cf-client-id-456 secret=cf-client-secret-789",
            server_url
        );
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0; 4096];
            let _ = stream.read(&mut buffer).await.unwrap();
            let response = format!(
                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });

        let session = ImmichSession::from_credentials(config.clone()).unwrap();
        let error = session
            .run(|client| async move { client.get_albums().await })
            .await
            .unwrap_err();

        config.assert_credential_free(&error);
    }

    #[tokio::test]
    async fn redacts_credentials_an_operation_echoes_into_its_error() {
        let config = AuthConfig::test_fixture("http://127.0.0.1:1");
        let session = ImmichSession::from_credentials(config.clone()).unwrap();
        let echoed = format!(
            "boom {} {} {} {}",
            config.server_url,
            config.api_key,
            config.cloudflare_client_id.as_ref().unwrap(),
            config.cloudflare_client_secret.as_ref().unwrap(),
        );

        let error = session
            .run(|_client| async move { Err::<(), _>(echoed) })
            .await
            .unwrap_err();

        assert!(error.contains("[redacted]"), "{error}");
        config.assert_credential_free(&error);
    }

    fn cached_session() -> CachedSession {
        let credentials = AuthConfig::test_fixture("http://127.0.0.1:2");
        CachedSession {
            client: Arc::new(ImmichClient::from_credentials(&credentials).unwrap()),
            account_id: credentials.account_id(),
            credentials,
        }
    }

    // These use their own cache, because ending the shared generation would disturb other tests.
    #[test]
    fn clearing_the_cache_drops_the_cached_client() {
        let mut cache = SessionCache::default();
        cache.store(cache.generation, cached_session());
        assert!(cache.cached.is_some());

        cache.clear();

        assert!(cache.cached.is_none());
    }

    #[test]
    fn credentials_read_before_a_sign_out_are_not_cached_after_it() {
        let mut cache = SessionCache::default();
        let generation = cache.generation;

        cache.clear();
        cache.store(generation, cached_session());

        assert!(cache.cached.is_none());
    }

    #[test]
    fn a_session_is_current_until_the_generation_ends() {
        let session =
            ImmichSession::from_credentials(AuthConfig::test_fixture("http://127.0.0.1:1"))
                .unwrap();
        assert!(session.is_current());
        assert!(!session.signed_out().is_current());
    }

    #[test]
    fn opens_a_session_from_a_credentials_source() {
        let config = AuthConfig::test_fixture("http://127.0.0.1:1");

        let session = ImmichSession::from_credentials_source(|| Ok(Some(config))).unwrap();
        assert!(!session.account_id().is_empty());

        let missing = ImmichSession::from_credentials_source(|| Ok(None));
        assert_eq!(missing.err().unwrap(), "Not authenticated");

        let unreadable = ImmichSession::from_credentials_source(|| Err("keyring offline".into()));
        assert_eq!(unreadable.err().unwrap(), "keyring offline");
    }

    #[test]
    fn account_identity_is_stable_per_account_and_differs_between_accounts() {
        let config = AuthConfig::test_fixture("http://127.0.0.1:1");
        let first = ImmichSession::from_credentials(config.clone()).unwrap();
        let second = ImmichSession::from_credentials(config.clone()).unwrap();
        let mut other_config = config;
        other_config.api_key = "another-api-key".to_string();
        let other = ImmichSession::from_credentials(other_config).unwrap();

        assert_eq!(first.account_id(), second.account_id());
        assert_ne!(first.account_id(), other.account_id());
    }

    #[tokio::test]
    async fn archive_prepare_errors_never_contain_any_credential() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let config = AuthConfig::test_fixture(&format!("http://{address}"));
        let session = ImmichSession::from_credentials(config.clone()).unwrap();

        let raw = ImmichClient::new(
            config.server_url.clone(),
            config.api_key.clone(),
            true,
            None,
            None,
        )
        .unwrap()
        .prepare_archive_download(&["asset-1".to_string()])
        .await
        .err()
        .unwrap();
        assert!(raw.contains(&config.server_url), "precondition: {raw}");

        let error = session
            .run(|client| async move {
                client
                    .prepare_archive_download(&["asset-1".to_string()])
                    .await
            })
            .await
            .err()
            .unwrap();

        config.assert_credential_free(&error);
    }

    #[tokio::test]
    async fn archive_save_errors_never_contain_any_credential() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0; 4096];
            let _ = stream.read(&mut buffer).await.unwrap();
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Disposition: attachment; filename=\"photos.zip\"\r\nContent-Length: 100\r\nConnection: close\r\n\r\nshort",
                )
                .await
                .unwrap();
        });
        let config = AuthConfig::test_fixture(&format!("http://{address}"));
        let destination =
            std::env::temp_dir().join(format!("lymic-session-{}.zip", Uuid::new_v4()));
        let session = ImmichSession::from_credentials(config.clone()).unwrap();
        let prepare = |client: Arc<ImmichClient>| async move {
            client
                .prepare_archive_download(&["asset-1".to_string()])
                .await
        };

        let archive = session.run(prepare).await.unwrap();
        let error = session
            .save_archive(archive, &destination)
            .await
            .err()
            .unwrap();

        assert!(error.starts_with("Failed to download archive"), "{error}");
        config.assert_credential_free(&error);
        assert!(!destination.exists());
    }

    #[tokio::test]
    async fn redacts_the_server_url_even_when_the_client_normalizes_it() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let config = AuthConfig::test_fixture(&format!("HTTP://LocalHost:{port} "));
        let session = ImmichSession::from_credentials(config).unwrap();

        let error = session
            .run(|client| async move { client.get_albums().await })
            .await
            .unwrap_err();

        assert!(!error.to_lowercase().contains("localhost"), "{error}");
        assert!(!error.contains(&port.to_string()), "{error}");
    }

    #[tokio::test]
    async fn connection_errors_never_contain_the_server_url() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let config = AuthConfig::test_fixture(&format!("http://{address}"));

        let session = ImmichSession::from_credentials(config.clone()).unwrap();
        let error = session
            .run(|client| async move { client.get_albums().await })
            .await
            .unwrap_err();

        config.assert_credential_free(&error);
    }

    #[test]
    fn local_http_is_only_accepted_after_the_persisted_opt_in() {
        let mut config = AuthConfig::test_fixture("http://localhost");
        assert!(ImmichSession::from_credentials(config.clone()).is_ok());

        config.allow_local_http = false;
        let error = ImmichSession::from_credentials(config.clone())
            .err()
            .unwrap();
        config.assert_credential_free(&error);
    }

    #[test]
    fn a_credential_change_yields_a_new_client_and_the_same_credentials_reuse_one() {
        let first_config = AuthConfig::test_fixture("http://127.0.0.1:1");
        let mut changed_config = first_config.clone();
        changed_config.api_key = "rotated-api-key".to_string();

        let first = ImmichSession::from_credentials(first_config.clone()).unwrap();
        let changed = ImmichSession::from_credentials(changed_config.clone()).unwrap();

        assert!(!Arc::ptr_eq(&first.client(), &changed.client()));
        assert_eq!(changed.credentials(), &changed_config);
        assert_ne!(first.account_id(), changed.account_id());
    }

    #[test]
    fn invalid_stored_credentials_fail_without_leaking_them() {
        let mut config = AuthConfig::test_fixture("http://127.0.0.1:1");
        config.cloudflare_client_secret = None;
        let error = ImmichSession::from_credentials(config.clone())
            .err()
            .unwrap();
        assert!(!error.contains(&config.api_key));
    }
}
