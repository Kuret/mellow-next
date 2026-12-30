use anyhow::{Context, Result, ensure};
use std::{env, fs, path::Path};
use webkit6::{
    CookiePersistentStorage, NetworkSession, TLSErrorsPolicy, UserContentFilter,
    UserContentFilterStore, WebsiteDataTypes, glib,
};

// WebKitGTK has no public flush call. With 2.54.6 the network process
// batches localStorage changes for 500 ms. Keep pumping the main loop
// after closing the views, then let already queued storage work finish
// before the supervisor reaps this helper's process group. Fetch is a
// round trip to that queue, not a request to commit a transaction.
pub async fn finish_writes(session: &NetworkSession) {
    use std::time::Duration;

    glib::timeout_future(Duration::from_millis(650)).await;
    if let Some(manager) = session.website_data_manager() {
        let _ = glib::future_with_timeout(
            Duration::from_secs(2),
            manager.fetch_future(WebsiteDataTypes::LOCAL_STORAGE),
        )
        .await;
    }
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str()
        .context("WebKit requires a UTF-8 data directory.")
}

pub fn open(saved: Option<&Path>, dedicated: bool) -> Result<NetworkSession> {
    let session = if !dedicated {
        // Ephemeral WebKit drops CacheStorage when the last tab closes,
        // even with a NetworkSession still alive. Keep a multi-tab session's
        // working files under the supervisor's private, disposable home.
        let root = match saved {
            Some(path) => path.canonicalize()?,
            None => env::current_dir()?,
        };
        let data = root.join("data");
        let cache = root.join("cache");
        let cookies = data.join("cookies.sqlite");
        for path in [&data, &cache] {
            fs::create_dir_all(path)?;
            ensure!(
                path.canonicalize()? == *path,
                "Invalid WebKit data directory."
            );
        }
        for suffix in ["", "-journal", "-shm", "-wal"] {
            let link = data.join(format!("cookies.sqlite{suffix}"));
            ensure!(!link.is_symlink(), "Invalid WebKit cookie file.");
        }
        let session = NetworkSession::new(Some(utf8(&data)?), Some(utf8(&cache)?));
        let manager = session
            .website_data_manager()
            .context("WebKit storage is unavailable.")?;
        ensure!(
            !manager.is_ephemeral()
                && !session.is_ephemeral()
                && manager.base_data_directory().as_deref() == Some(utf8(&data)?)
                && manager.base_cache_directory().as_deref() == Some(utf8(&cache)?),
            "WebKit did not open the assigned data directory."
        );
        if saved.is_some() {
            session
                .cookie_manager()
                .context("WebKit cookies are unavailable.")?
                .set_persistent_storage(utf8(&cookies)?, CookiePersistentStorage::Sqlite);
        }
        session
    } else {
        ensure!(
            saved.is_none(),
            "A private WebKit session cannot open saved site data."
        );
        let session = NetworkSession::new_ephemeral();
        ensure!(
            session.is_ephemeral(),
            "WebKit could not start a temporary session."
        );
        session
    };
    if let Some(manager) = session.website_data_manager() {
        manager.set_favicons_enabled(true);
    }
    session.set_tls_errors_policy(TLSErrorsPolicy::Fail);
    session.set_persistent_credential_storage_enabled(false);
    session.set_itp_enabled(true);
    Ok(session)
}

/// Run on the packaging host. Only the pinned rules go into this store.
pub async fn compile(path: &Path) -> Result<UserContentFilter> {
    let store = UserContentFilterStore::new(utf8(path)?);
    let data = glib::Bytes::from_owned(mellow_blocking::webkit_rules()?);
    let id = mellow_blocking::WEBKIT_FILTER_ID;
    store.save_future(id, &data).await?;
    Ok(store.load_future(id).await?)
}

pub async fn shield() -> Result<UserContentFilter> {
    let mut bundled = env::current_exe()?;
    bundled.set_file_name("webkit-filters");
    if bundled.is_dir() && !bundled.is_symlink() {
        let store = UserContentFilterStore::new(utf8(&bundled)?);
        if let Ok(filter) = store.load_future(mellow_blocking::WEBKIT_FILTER_ID).await {
            return Ok(filter);
        }
    }
    // A distribution upgrade may change WebKit's binary format. Never
    // disable protection if that happens. Recompile in the disposable
    // helper home, without trying to modify the installation.
    compile(&env::current_dir()?.join("filter")).await
}
