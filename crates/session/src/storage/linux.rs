//! One application-specific key per managed file, stored by Secret Service.
//! User credentials and browsing records never cross this interface.
use super::DeviceStorage;
use futures_lite::future::block_on;
use oo7::dbus::{Collection, Service};
use zeroize::Zeroizing;

pub struct LinuxStorage;

async fn keyring(create: bool) -> Option<Collection> {
    let service = Service::encrypted().await.ok()?;
    let collection = if create {
        service.default_collection().await.ok()?
    } else {
        service
            .with_alias(Service::DEFAULT_COLLECTION)
            .await
            .ok()??
    };
    if collection.is_locked().await.ok()? {
        collection.unlock(None).await.ok()?;
    }
    Some(collection)
}

fn attributes(slot: &str) -> Vec<(&str, &str)> {
    vec![("application", "app.mellownext.device.v1"), ("slot", slot)]
}

impl DeviceStorage for LinuxStorage {
    fn protect(&self, slot: String, key: Vec<u8>) -> Option<Vec<u8>> {
        let key = Zeroizing::new(key);
        block_on(async {
            let collection = keyring(true).await?;
            collection
                .create_item("Mellow Next", &attributes(&slot), key, false, None)
                .await
                .ok()?;
            Some(vec![])
        })
    }

    fn recover(&self, slot: String, wrapped: Vec<u8>) -> Option<Vec<u8>> {
        if !wrapped.is_empty() {
            return None;
        }
        block_on(async {
            let collection = keyring(false).await?;
            let items = collection.search_items(&attributes(&slot)).await.ok()?;
            let [item] = items.as_slice() else {
                return None;
            };
            if item.is_locked().await.ok()? {
                item.unlock(None).await.ok()?;
            }
            Some(item.secret().await.ok()?.to_vec())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Id, Key, Session};
    use std::{env, fs, path::PathBuf, sync::Arc};

    #[test]
    #[ignore = "Use scripts/test-keyring.sh to isolate the service and home directory."]
    fn isolated_secret_service() {
        let dir = PathBuf::from(env::var_os("MELLOW_PRIVATE_KEYRING").unwrap());
        assert_eq!(
            dir.join("home"),
            PathBuf::from(env::var_os("HOME").unwrap())
        );
        let mode = env::var("MELLOW_KEYRING_STEP").unwrap();
        let data_dir = if mode == "missing" { "empty" } else { "data" };
        assert_eq!(
            dir.join(data_dir),
            PathBuf::from(env::var_os("XDG_DATA_HOME").unwrap())
        );
        let data = dir.join("browser");
        if mode == "create" {
            let key = Key::generate().encode().into_bytes();
            let slot = Id::new_v4().to_string();
            assert!(
                LinuxStorage
                    .protect(slot.clone(), key.clone())
                    .unwrap()
                    .is_empty()
            );
            assert!(
                LinuxStorage
                    .recover(Id::new_v4().to_string(), vec![])
                    .is_none()
            );
            assert!(LinuxStorage.recover(slot, vec![]).unwrap() == key);
            let session = Session::managed(&data, Arc::new(LinuxStorage)).unwrap();
            session
                .open_url(String::new(), "https://keyring.test/".into())
                .unwrap();
            session.lock().unwrap();
            session.unlock().unwrap();
        } else {
            let saved = fs::read(data.join("local.mellow.json")).unwrap();
            let opened = Session::managed(&data, Arc::new(LinuxStorage));
            if mode == "restart" {
                assert_eq!(opened.unwrap().sidebar().rows[0].host, "keyring.test");
            } else {
                assert_eq!(mode, "missing");
                assert!(opened.is_err());
            }
            assert_eq!(saved, fs::read(data.join("local.mellow.json")).unwrap());
        }
    }
}
