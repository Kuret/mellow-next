//! Current-user DPAPI. No machine-wide key and no UI prompt on a network thread.
use super::DeviceStorage;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
use zeroize::{Zeroize, Zeroizing};

pub struct WindowsStorage;

fn transform(slot: &str, data: Vec<u8>, protect: bool) -> Option<Vec<u8>> {
    let mut data = Zeroizing::new(data);
    let mut entropy = format!("app.mellownext.device.v1/{slot}").into_bytes();
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into().ok()?,
        pbData: data.as_mut_ptr(),
    };
    let purpose = CRYPT_INTEGER_BLOB {
        cbData: entropy.len().try_into().ok()?,
        pbData: entropy.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: Both inputs own stable buffers until the call returns. The
    // reserved pointers are null and the output starts empty. DPAPI owns
    // allocation and documents LocalFree for the caller on success.
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &input,
                null(),
                &purpose,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                &purpose,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 || output.pbData.is_null() {
        return None;
    }
    // SAFETY: The successful call returned cbData initialized bytes. No
    // reference to that allocation survives the wipe and release below.
    unsafe {
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let value = bytes.to_vec();
        bytes.zeroize();
        LocalFree(output.pbData.cast());
        Some(value)
    }
}

impl DeviceStorage for WindowsStorage {
    fn protect(&self, slot: String, key: Vec<u8>) -> Option<Vec<u8>> {
        transform(&slot, key, true)
    }

    fn recover(&self, slot: String, wrapped: Vec<u8>) -> Option<Vec<u8>> {
        transform(&slot, wrapped, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Id, Key, Session};
    use std::{fs, sync::Arc};

    #[test]
    fn current_user_round_trip_is_bound_to_the_random_slot() {
        let key = Key::generate().encode().into_bytes();
        let slot = Id::new_v4().to_string();
        let wrapped = WindowsStorage.protect(slot.clone(), key.clone()).unwrap();
        assert!(!wrapped.windows(key.len()).any(|part| part == key));
        assert!(
            WindowsStorage
                .recover(Id::new_v4().to_string(), wrapped.clone())
                .is_none()
        );
        assert!(
            WindowsStorage
                .recover(slot.clone(), wrapped[..4].to_vec())
                .is_none()
        );
        assert!(WindowsStorage.recover(slot, wrapped).unwrap() == key);
    }

    #[test]
    fn a_windows_profile_reopens_with_its_ordinary_tabs() {
        let dir = tempfile::tempdir().unwrap();
        let local = Session::managed(dir.path(), Arc::new(WindowsStorage)).unwrap();
        let id = local
            .open_url(String::new(), "https://desktop.test/".into())
            .unwrap()
            .id;
        local.lock().unwrap();
        local.unlock().unwrap();
        drop(local);
        let file = fs::read_to_string(dir.path().join("local.mellow.json")).unwrap();
        assert!(file.contains("mellowDevice"));
        assert!(!file.contains("endpoint") && !file.contains("token"));
        let next = Session::managed(dir.path(), Arc::new(WindowsStorage)).unwrap();
        assert_eq!(next.sidebar().rows[0].id, id);
    }
}
