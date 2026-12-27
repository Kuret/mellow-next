//! The ad hoc macOS app uses the login keychain. iOS Keychain items use
//! device-only protection and are unavailable until the device is unlocked.
use super::DeviceStorage;
use security_framework::passwords::{
    PasswordOptions, generic_password, set_generic_password_options,
};
use zeroize::Zeroizing;

pub struct AppleStorage;

fn options(slot: &str) -> PasswordOptions {
    PasswordOptions::new_generic_password("app.mellownext.device.v1", slot)
}

impl DeviceStorage for AppleStorage {
    fn protect(&self, slot: String, key: Vec<u8>) -> Option<Vec<u8>> {
        let key = Zeroizing::new(key);
        let mut item = options(&slot);
        item.set_label("Mellow Next");
        #[cfg(target_os = "ios")]
        {
            use security_framework::access_control::{ProtectionMode, SecAccessControl};
            item.set_access_control(
                SecAccessControl::create_with_protection(
                    Some(ProtectionMode::AccessibleWhenUnlockedThisDeviceOnly),
                    0,
                )
                .ok()?,
            );
        }
        set_generic_password_options(&key, item).ok()?;
        Some(vec![])
    }

    fn recover(&self, slot: String, wrapped: Vec<u8>) -> Option<Vec<u8>> {
        if !wrapped.is_empty() {
            return None;
        }
        generic_password(options(&slot)).ok()
    }
}
