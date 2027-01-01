use super::*;
use adblock::resources::{
    InMemoryResourceStorage, Resource, ResourceImpl, ResourceStorageBackend, ResourceType,
};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use sha2::{Digest, Sha256};
use std::{cell::Cell, collections::HashSet, sync::OnceLock};

/// Pinned resources from `resources/ublock/library.json`. The file is a JSON
/// array of adblock 0.14 Resource objects with standard base64 content,
/// canonical dependency names, optional aliases, permission 0 or 1, and
/// optional world "ISOLATED". Scriptlets use named function declarations.
pub struct Library {
    storage: InMemoryResourceStorage,
    isolated: HashSet<String>,
    scriptlets: HashSet<String>,
}

impl Library {
    /// Hash the exact bytes before parsing. Only the lowercase SHA-256 from
    /// `resources/ublock/pin.json` (library_sha256) is accepted by this build.
    pub fn open(bytes: &[u8]) -> Result<Arc<Self>, OpenError> {
        if bytes.len() > 16 * 1024 * 1024
            || format!("{:x}", Sha256::digest(bytes)) != env!("MELLOW_LIBRARY_SHA256")
        {
            return Err(OpenError::Library);
        }
        let entries: Vec<serde_json::Value> =
            serde_json::from_slice(bytes).map_err(|_| OpenError::Library)?;
        let mut storage = InMemoryResourceStorage::default();
        let mut isolated = HashSet::new();
        let mut scriptlets = HashSet::new();
        for entry in entries {
            let separate = entry["world"] == "ISOLATED";
            let mut resource: Resource =
                serde_json::from_value(entry).map_err(|_| OpenError::Library)?;
            if resource.kind == ResourceType::Template || resource.permission.to_bits() > 1 {
                return Err(OpenError::Library);
            }
            if resource.name.starts_with("trusted-")
                || resource.aliases.iter().any(|a| a.starts_with("trusted-"))
            {
                resource.permission = adblock::resources::PermissionMask::from_bits(1);
            }
            // adblock also accepts JavaScript replacements as templates.
            // Permit only the pinned function declarations in +js filters.
            if resource.kind.supports_scriptlet_injection()
                && resource
                    .content
                    .starts_with(&BASE64_STANDARD.encode(b"function "))
            {
                scriptlets.insert(resource.name.clone());
                scriptlets.extend(resource.aliases.iter().cloned());
            }
            if separate {
                isolated.insert(resource.name.clone());
                isolated.extend(resource.aliases.iter().cloned());
            }
            storage
                .add_resource(resource)
                .map_err(|_| OpenError::Library)?;
        }
        Ok(Arc::new(Self {
            storage,
            isolated,
            scriptlets,
        }))
    }
}

// adblock resolves resources synchronously and returns one script. Filter
// lookups for the second pass without mutating a shared engine or copying
// its index. Both worlds can resolve fn/javascript dependencies.
thread_local! { static WORLD: Cell<Option<bool>> = const { Cell::new(None) }; }
pub(super) fn cosmetics<T>(isolated: bool, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<bool>);
    impl Drop for Reset {
        fn drop(&mut self) {
            WORLD.set(self.0);
        }
    }
    let _reset = Reset(WORLD.replace(Some(isolated)));
    f()
}
pub(super) struct Backend(pub Arc<OnceLock<Arc<Library>>>);
impl ResourceStorageBackend for Backend {
    fn get_resource(&self, name: &str) -> Option<ResourceImpl> {
        let library = self.0.get()?;
        match WORLD.get() {
            None if library.scriptlets.contains(name) => return None,
            Some(isolated)
                if !name.ends_with(".fn")
                    && (!library.scriptlets.contains(name)
                        || isolated != library.isolated.contains(name)) =>
            {
                return None;
            }
            _ => {}
        }
        library.storage.get_resource(name)
    }
}
