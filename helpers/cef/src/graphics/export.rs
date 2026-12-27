//! Only an independent copy can outlive CEF's accelerated paint callback.
//! A new texture per delivered image avoids writing a buffer still sampled
//! by the shell. The kernel releases it when both clients drop their handles.
use super::{Device, Target, context};
use anyhow::{Context as _, Result, ensure};
use gbm::{BufferObjectFlags, Device as Gbm, Format, Modifier};
use glow::HasContext as _;
use khronos_egl as egl;
use mellow_surface::{
    Size,
    graphics::{DmaBuffer, Layout},
};
use std::{
    ffi::{CStr, c_char, c_void},
    fs::{File, OpenOptions},
    os::fd::AsRawFd,
};

const DEVICE_EXT: i32 = 0x322c;
const RENDER_NODE_EXT: i32 = 0x3377;
type QueryDisplay =
    unsafe extern "system" fn(egl::EGLDisplay, i32, *mut egl::Attrib) -> egl::Boolean;
type QueryDevice = unsafe extern "system" fn(*mut c_void, i32) -> *const c_char;

pub(super) struct Exporter(Gbm<File>);

impl Exporter {
    pub fn new(egl: &context::Context) -> Result<Self> {
        // Use the display's own render node. Never open a primary KMS
        // device or infer the card from enumeration order on hybrid systems.
        let mut device = 0;
        // SAFETY: signatures from EGL_EXT_device_query. A successful device
        // query returns a driver-owned NUL-terminated string.
        let path = unsafe {
            let query = std::mem::transmute::<extern "system" fn(), QueryDisplay>(
                egl.function("eglQueryDisplayAttribEXT")?,
            );
            let name = std::mem::transmute::<extern "system" fn(), QueryDevice>(
                egl.function("eglQueryDeviceStringEXT")?,
            );
            ensure!(
                query(egl.display.as_ptr(), DEVICE_EXT, &mut device) == egl::TRUE && device != 0,
                "Missing graphics device."
            );
            let path = name(device as *mut _, RENDER_NODE_EXT);
            ensure!(!path.is_null(), "Missing render node.");
            CStr::from_ptr(path).to_str()?
        };
        ensure!(
            path.strip_prefix("/dev/dri/renderD")
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())),
            "Unexpected render node."
        );
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        Ok(Self(Gbm::new(file)?))
    }

    fn allocate(&self, size: Size) -> Result<DmaBuffer> {
        // EGL_MESA_image_dma_buf_export can report an implicit modifier.
        // Vulkan needs a known layout, so require a single linear plane.
        let bo = self.0.create_buffer_object_with_modifiers2::<()>(
            size.width(),
            size.height(),
            Format::Argb8888,
            std::iter::once(Modifier::Linear),
            BufferObjectFlags::RENDERING,
        )?;
        ensure!(
            bo.modifier() == Modifier::Linear
                && bo.plane_count() == 1
                && bo.format() == Format::Argb8888,
            "The driver did not allocate a linear image."
        );
        DmaBuffer::new(
            Layout {
                size,
                format: mellow_surface::graphics::ARGB,
                modifier: 0,
                stride: bo.stride(),
                offset: bo.offset(0),
            },
            bo.fd()?,
        )
    }
}

impl Device {
    pub(super) fn copy(&self, source: &Target<'_>, size: Size) -> Result<DmaBuffer> {
        let export = self
            .exporter
            .as_ref()
            .context("Graphics export unavailable.")?;
        let (width, height) = size.pair();
        let gl = &self.gl;
        let frame = export.allocate(size)?;
        let fd = frame.export()?;
        let layout = frame.layout();
        let image = self.import_attributes(&[
            egl::WIDTH as usize,
            width as usize,
            egl::HEIGHT as usize,
            height as usize,
            super::LINUX_DRM_FOURCC_EXT,
            layout.format as usize,
            super::PLANE_FD[0],
            fd.as_raw_fd() as usize,
            super::PLANE_FD[0] + 1,
            layout.offset as usize,
            super::PLANE_FD[0] + 2,
            layout.stride as usize,
            super::PLANE0_MODIFIER_LO,
            0,
            super::PLANE0_MODIFIER_LO + 1,
            0,
            egl::ATTRIB_NONE,
        ])?;
        let target = Target::new(gl)?;
        // SAFETY: the current context owns the destination. The source is
        // read-only. Complete the blit before CEF can recycle its storage.
        unsafe {
            (self.bind)(glow::TEXTURE_2D, image.1.as_ptr());
            target.attach()?;
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(source.framebuffer));
            gl.blit_framebuffer(
                0,
                0,
                width,
                height,
                0,
                0,
                width,
                height,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.finish();
            ensure!(
                gl.get_error() == glow::NO_ERROR,
                "Cannot copy the Chromium texture."
            );
        }
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a render node with EGL DMA-BUF support"]
    fn exported_colors_survive_reuse_of_the_source() -> Result<()> {
        let device = Device::new()?;
        for size in [
            Size::new(720, 460),
            Size::new(721, 461),
            Size::new(1920, 1080),
            Size::new(2560, 1440),
        ] {
            let frame = {
                let _current = device.egl.enter()?;
                let gl = &device.gl;
                let source = Target::new(gl)?;
                let (w, h) = size.pair();
                // SAFETY: this test owns both targets and the context guard.
                unsafe {
                    gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, w, h);
                    source.attach()?;
                    gl.clear_color(0.25, 0.5, 0.75, 1.);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                    gl.enable(glow::SCISSOR_TEST);
                    gl.scissor(0, 0, 2, 2);
                    gl.clear_color(0., 1., 0., 1.);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                    gl.disable(glow::SCISSOR_TEST);
                    let frame = device.copy(&source, size)?;
                    source.attach()?;
                    gl.clear_color(0., 0., 0., 1.);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                    gl.finish();
                    frame
                }
            };
            let layout = frame.layout();
            let readback = frame.readback()?;
            eprintln!("{layout:?}");
            let fd = frame.export()?;
            drop(frame);
            let mut source = cef::AcceleratedPaintInfo {
                plane_count: 1,
                format: if layout.format == mellow_surface::graphics::ARGB {
                    cef::ColorType::BGRA_8888
                } else {
                    cef::ColorType::RGBA_8888
                },
                modifier: layout.modifier,
                ..Default::default()
            };
            let (width, height) = size.pair();
            source.extra.coded_size = cef::Size { width, height };
            source.planes[0].stride = layout.stride;
            source.planes[0].offset = layout.offset.into();
            source.planes[0].fd = fd.as_raw_fd();
            let super::super::Capture::Bytes(bytes) = device.capture(&source, None)? else {
                anyhow::bail!("Expected a readback for the color check.");
            };
            ensure!(readback.pixels == bytes, "Inconsistent linear readback.");
            assert_eq!(&bytes[..4], &[0, 255, 0, 255]);
            assert_eq!(&bytes[bytes.len() - 4..], &[191, 128, 64, 255]);
        }
        Ok(())
    }
}
