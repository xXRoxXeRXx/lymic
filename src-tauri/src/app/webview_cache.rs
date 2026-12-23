//! Removes media that earlier versions let WebView2 store in its HTTP cache.
//!
//! Up to 0.40.0 thumbnails were cacheable for a year, and WebView2 kept them on disk beyond a
//! sign-out. Responses are `no-store` now, so clearing the old cache once is enough. Only the HTTP
//! cache goes: `localStorage` (theme and locale) lives elsewhere in the profile. Other platforms
//! serve the media through custom schemes, not `http://*.localhost`, so this is Windows only.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

const MARKER: &str = "webview-cache-cleared-v1";

/// Clears the old cache on the first start that can. Must run before any WebView exists, because
/// WebView2 keeps the files open. On failure the next start tries again.
pub(super) fn clear_legacy_cache(identifier: &str) {
    let Some(local_data) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return;
    };
    if let Err(error) = clear_once(&local_data.join(identifier)) {
        eprintln!("Failed to clear the old WebView cache: {error}");
    }
}

fn clear_once(app_dir: &Path) -> io::Result<()> {
    let marker = app_dir.join(MARKER);
    if marker.exists() {
        return Ok(());
    }
    let profile = app_dir.join("EBWebView").join("Default");
    let discarded = profile.join("Cache.lymic-discarded");
    remove_dir_if_present(&discarded)?;
    // Renaming fails as a whole while another instance uses the cache, so it is never half deleted.
    match fs::rename(profile.join("Cache"), &discarded) {
        Ok(()) => remove_dir_if_present(&discarded)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::create_dir_all(app_dir)?;
    fs::write(marker, [])
}

fn remove_dir_if_present(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_dir() -> PathBuf {
        std::env::temp_dir().join(format!("lymic-webview-cache-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn clears_only_the_http_cache_and_only_once() {
        let app = app_dir();
        let profile = app.join("EBWebView").join("Default");
        let cached = profile.join("Cache").join("Cache_Data").join("f_1");
        let preferences = profile.join("Local Storage").join("db");
        for file in [&cached, &preferences] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, b"x").unwrap();
        }

        clear_once(&app).unwrap();
        assert!(!profile.join("Cache").exists());
        assert!(!profile.join("Cache.lymic-discarded").exists());
        assert!(preferences.exists());

        fs::create_dir_all(cached.parent().unwrap()).unwrap();
        fs::write(&cached, b"new").unwrap();
        clear_once(&app).unwrap();
        assert!(cached.exists());
        fs::remove_dir_all(app).unwrap();
    }

    #[test]
    fn a_fresh_install_has_nothing_to_clear() {
        let app = app_dir();
        clear_once(&app).unwrap();
        assert!(app.join(MARKER).exists());
        fs::remove_dir_all(app).unwrap();
    }

    #[test]
    fn a_cache_in_use_is_left_whole_and_retried() {
        let app = app_dir();
        let cache = app.join("EBWebView").join("Default").join("Cache");
        fs::create_dir_all(&cache).unwrap();
        let open = fs::File::create(cache.join("index")).unwrap();

        assert!(clear_once(&app).is_err());
        assert!(cache.join("index").exists());
        assert!(!app.join(MARKER).exists());

        drop(open);
        clear_once(&app).unwrap();
        assert!(!cache.exists());
        fs::remove_dir_all(app).unwrap();
    }
}
