use anyhow::{Context, Result, ensure};
use std::{env, fs, path::Path};
use webkit6::{
    CookiePersistentStorage, NetworkSession, TLSErrorsPolicy, UserContentFilter,
    UserContentFilterStore, glib,
};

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
    session.connect_download_started(|_, download| download.cancel());
    Ok(session)
}

fn rule(host: &str) -> serde_json::Value {
    // Match the request host, not the domain that initiated it. Keep
    // top-level documents out of the list, as on iOS.
    let host = host.replace('.', r"\.");
    serde_json::json!({
        "trigger": {
            "url-filter":format!(r"^https?://([^/:?#@]+\.)?{host}\.?[:/]"),
            "url-filter-is-case-sensitive":true,
            "resource-type":["image","style-sheet","script","font","raw","media"]
        },
        "action":{"type":"block"}
    })
}

/// The compiled rule store is local to this process's temporary home.
pub async fn shield() -> Result<UserContentFilter> {
    let path = env::current_dir()?.join("filter");
    let store = UserContentFilterStore::new(utf8(&path)?);
    let list: Vec<_> = mellow_address::filter_domains()
        .into_iter()
        .map(rule)
        .collect();
    let data = glib::Bytes::from_owned(serde_json::to_vec(&list)?);
    Ok(store.save_future("mellow", &data).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shield_matches_only_at_a_host_boundary() {
        let rule = rule("ad.test");
        assert_eq!(
            rule["trigger"]["url-filter"],
            r"^https?://([^/:?#@]+\.)?ad\.test\.?[:/]"
        );
        assert!(
            !rule["trigger"]["resource-type"]
                .as_array()
                .unwrap()
                .iter()
                .any(|k| k == "document")
        );
    }
}
