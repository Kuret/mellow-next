//! Register the Chromium frame as a normal GPUI image. The original NT
//! resource stays open while a view can still repaint after device loss.
use gpui::ImageId;
use gpui_renderer_d3d11::external::{Device, Image, ImageSource, Registration};
use mellow_host::direct3d::SharedImage;
use std::sync::Arc;

#[path = "graphics/trace.rs"]
mod trace;

pub(crate) fn register(id: ImageId, source: SharedImage) -> Registration {
    Registration::new(id, Arc::new(Frame(source)))
}

struct Frame(SharedImage);

impl ImageSource for Frame {
    unsafe fn import(&self, device: &Device) -> anyhow::Result<Image> {
        let size = self.0.size();
        let extent = (size.width(), size.height());
        // SAFETY: GPUI calls this on its atlas upload path with serialized
        // access to the immediate device context. Do not retain the device.
        match unsafe { self.0.import(device) } {
            Ok(texture) => {
                trace::record(extent, None);
                Ok(Image::Texture(texture))
            }
            Err(error) => {
                // A hybrid GPU can put GPUI and Chromium on different
                // adapters. Import via the source adapter in that case.
                let frame = self.0.readback()?;
                trace::record(extent, Some(error));
                Ok(Image::Bgra {
                    width: extent.0,
                    height: extent.1,
                    pixels: frame.pixels,
                })
            }
        }
    }
}
