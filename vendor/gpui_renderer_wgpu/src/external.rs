//! Local Mellow Next extension to gpui_renderer_wgpu 0.3.0.
//!
//! Register a texture by the same image identity GPUI already uses for
//! clipping, caching and removal. Import only when the image is painted.
//! The registration owns the source so it can also handle device recovery.

use gpui::ImageId;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, OnceLock, Weak},
};

/// Optional device creation hook for native texture interop. Returning
/// None uses GPUI's normal adapter request.
pub type DeviceFactory =
    fn(&wgpu::Adapter, &wgpu::DeviceDescriptor<'_>) -> Option<(wgpu::Device, wgpu::Queue)>;

static FACTORY: OnceLock<DeviceFactory> = OnceLock::new();

pub fn set_device_factory(factory: DeviceFactory) -> bool {
    FACTORY.set(factory).is_ok()
}

pub(super) fn create_device(
    adapter: &wgpu::Adapter,
    descriptor: &wgpu::DeviceDescriptor<'_>,
) -> Option<(wgpu::Device, wgpu::Queue)> {
    FACTORY.get()?(adapter, descriptor)
}

/// Produce an initialized, sampleable 2D image on the supplied device.
/// Import must not call back into the atlas.
pub trait ImageSource: Send + Sync {
    fn import(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> anyhow::Result<wgpu::Texture>;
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
