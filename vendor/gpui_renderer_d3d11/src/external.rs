//! Local Mellow Next extension to gpui_renderer_d3d11 0.3.0.
//!
//! Register a texture by the same image identity GPUI already uses for
//! clipping, caching and removal. Import only when the image is painted.
//! The registration owns the source so it can also handle device recovery.

use gpui::ImageId;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Weak},
};

pub use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device as Device, ID3D11Texture2D as Texture,
};

pub enum Image {
    Texture(Texture),
    Bgra {
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    },
}

/// Import one initialized image using the atlas device. Never call back
/// into the atlas while importing.
pub trait ImageSource: Send + Sync {
    /// # Safety
    /// The renderer serializes access to its immediate device context.
    unsafe fn import(&self, device: &Device) -> anyhow::Result<Image>;
}

type Sources = HashMap<ImageId, Weak<dyn ImageSource>>;
static SOURCES: LazyLock<Mutex<Sources>> = LazyLock::new(Default::default);

pub struct Registration {
    id: ImageId,
    _source: Arc<dyn ImageSource>,
}

impl Registration {
    /// Each active registration needs a fresh RenderImage identity.
    pub fn new(id: ImageId, source: Arc<dyn ImageSource>) -> Self {
        let old = SOURCES.lock().insert(id, Arc::downgrade(&source));
        assert!(old.is_none(), "Repeated external image ID");
        Self {
            id,
            _source: source,
        }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        SOURCES.lock().remove(&self.id);
    }
}

pub(super) fn lookup(id: ImageId) -> Option<Arc<dyn ImageSource>> {
    SOURCES.lock().get(&id)?.upgrade()
}
