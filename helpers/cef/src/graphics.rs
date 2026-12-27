//! Import the borrowed CEF native pixmap during OnAcceleratedPaint only.
//! Its descriptors and storage can be reused as soon as the callback returns.
use anyhow::{Context as _, Result, bail, ensure};
use cef::{AcceleratedPaintInfo, ColorType};
use glow::{HasContext as _, NativeFramebuffer, NativeTexture};
use khronos_egl as egl;
use mellow_surface::{Size, graphics::DmaBuffer};

pub(super) enum Capture {
    Texture(DmaBuffer),
    Bytes(Vec<u8>),
}
use std::{cell::OnceCell, ffi::c_void, ptr};

#[path = "graphics/egl.rs"]
mod context;
#[path = "graphics/export.rs"]
mod export;

const LINUX_DMA_BUF_EXT: u32 = 0x3270;
const LINUX_DRM_FOURCC_EXT: usize = 0x3271;
const PLANE_FD: [usize; 4] = [0x3272, 0x3275, 0x3278, 0x3440];
const PLANE0_MODIFIER_LO: usize = 0x3443;
const INVALID_MODIFIER: u64 = 0x00ff_ffff_ffff_ffff;

type BindImage = unsafe extern "system" fn(u32, *mut c_void);

thread_local! {
    static DEVICE: OnceCell<Option<Device>> = const { OnceCell::new() };
}

pub(super) fn available() -> bool {
    DEVICE.with(|cell| {
        cell.get_or_init(|| match Device::new() {
            Ok(device) => Some(device),
            Err(e) => {
                eprintln!("Chromium texture import unavailable. {e}");
                None
            }
        })
        .is_some()
    })
}

pub(super) fn capture(info: &AcceleratedPaintInfo, view: Option<Size>) -> Result<Capture> {
    DEVICE.with(|cell| {
        cell.get()
            .and_then(Option::as_ref)
            .context("Graphics context unavailable.")?
            .capture(info, view)
    })
}

struct Device {
    gl: glow::Context,
    bind: BindImage,
    exporter: Option<export::Exporter>,
    sharing: std::cell::Cell<bool>,
    egl: context::Context,
}

impl Device {
    fn new() -> Result<Self> {
        let egl = context::Context::new()?;
        let current = egl.enter()?;
        // SAFETY: the loader and ES 3 context outlive this function table.
        // glEGLImageTargetTexture2DOES has the GL_OES_EGL_image ABI.
        let gl = unsafe {
            glow::Context::from_loader_function(|name| {
                egl.api
                    .get_proc_address(name)
                    .map_or(ptr::null(), |p| p as *const c_void)
            })
        };
        ensure!(
            gl.supported_extensions().contains("GL_OES_EGL_image"),
            "EGL image binding unavailable."
        );
        let bind = unsafe {
            std::mem::transmute::<extern "system" fn(), BindImage>(
                egl.function("glEGLImageTargetTexture2DOES")?,
            )
        };
        drop(current);
        let exporter = export::Exporter::new(&egl).ok();
        Ok(Self {
            gl,
            bind,
            sharing: std::cell::Cell::new(
                exporter.is_some() && std::env::var("MELLOW_DMABUF").as_deref() == Ok("2"),
            ),
            exporter,
            egl,
        })
    }

    fn import(&self, info: &AcceleratedPaintInfo) -> Result<context::Image<'_>> {
        self.import_attributes(&attributes(info)?)
    }

    fn import_attributes(&self, attributes: &[egl::Attrib]) -> Result<context::Image<'_>> {
        // SAFETY: EGL_EXT_image_dma_buf_import explicitly requires both
        // EGL_NO_CONTEXT and a null EGLClientBuffer. CEF owns the input FDs.
        let image = unsafe {
            self.egl.api.create_image(
                self.egl.display,
                egl::Context::from_ptr(egl::NO_CONTEXT),
                LINUX_DMA_BUF_EXT,
                egl::ClientBuffer::from_ptr(ptr::null_mut()),
                attributes,
            )?
        };
        Ok(self.egl.image(image))
    }

    fn capture(&self, info: &AcceleratedPaintInfo, view: Option<Size>) -> Result<Capture> {
        let _current = self.egl.enter()?;
        let image = self.import(info)?;
        let gl = &self.gl;
        let width = info.extra.coded_size.width;
        let height = info.extra.coded_size.height;
        // SAFETY: the current context owns the framebuffer and texture.
        // The imported image stays alive through the synchronous readback.
        // GL_RGBA/UNSIGNED_BYTE uses exactly four bytes per pixel.
        unsafe {
            let from = Target::new(gl)?;
            (self.bind)(glow::TEXTURE_2D, image.1.as_ptr());
            from.attach()?;
            if self.sharing.get()
                && let Some(size) = view
            {
                match self.copy(&from, size) {
                    Ok(frame) => return Ok(Capture::Texture(frame)),
                    Err(error) => {
                        // Retain the live document if the driver cannot export.
                        eprintln!("Using Chromium readback. {error}");
                        self.sharing.set(false);
                        from.attach()?;
                    }
                }
            }
            let mut bytes = vec![0u8; (width * height * 4) as usize];
            let blue =
                gl.get_parameter_i32(glow::IMPLEMENTATION_COLOR_READ_FORMAT) as u32 == glow::BGRA;
            gl.read_pixels(
                0,
                0,
                width,
                height,
                if blue { glow::BGRA } else { glow::RGBA },
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut bytes)),
            );
            ensure!(
                gl.get_error() == glow::NO_ERROR,
                "Could not read the Chromium texture."
            );
            if !blue {
                for pixel in bytes.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
            }
            Ok(Capture::Bytes(bytes))
        }
    }
}

fn attributes(info: &AcceleratedPaintInfo) -> Result<Vec<egl::Attrib>> {
    let code = match info.format {
        ColorType::BGRA_8888 => u32::from_le_bytes(*b"AR24"),
        ColorType::RGBA_8888 => u32::from_le_bytes(*b"AB24"),
        _ => bail!("Unknown Chromium texture format."),
    };
    let extent = &info.extra.coded_size;
    ensure!(
        (1..=4096).contains(&extent.width) && (1..=2560).contains(&extent.height),
        "Invalid texture dimensions."
    );
    ensure!(
        (1..=4).contains(&info.plane_count),
        "Invalid texture plane count."
    );
    let mut list = vec![
        egl::WIDTH as usize,
        extent.width as usize,
        egl::HEIGHT as usize,
        extent.height as usize,
        LINUX_DRM_FOURCC_EXT,
        code as usize,
    ];
    for (i, p) in info.planes[..info.plane_count as usize].iter().enumerate() {
        ensure!(
            p.fd >= 0 && p.stride > 0 && p.stride <= i32::MAX as u32 && p.offset <= i32::MAX as u64,
            "Invalid texture plane."
        );
        let fd = PLANE_FD[i];
        list.extend([
            fd,
            p.fd as usize,
            fd + 1,
            p.offset as usize,
            fd + 2,
            p.stride as usize,
        ]);
        if info.modifier != INVALID_MODIFIER {
            let key = PLANE0_MODIFIER_LO + 2 * i;
            list.extend([
                key,
                info.modifier as u32 as usize,
                key + 1,
                (info.modifier >> 32) as usize,
            ]);
        }
    }
    list.push(egl::ATTRIB_NONE);
    Ok(list)
}

struct Target<'a> {
    gl: &'a glow::Context,
    texture: NativeTexture,
    framebuffer: NativeFramebuffer,
}

impl<'a> Target<'a> {
    fn new(gl: &'a glow::Context) -> Result<Self> {
        // SAFETY: only called under the current context guard.
        unsafe {
            let framebuffer = gl.create_framebuffer().map_err(anyhow::Error::msg)?;
            let texture = gl.create_texture().map_err(|e| {
                gl.delete_framebuffer(framebuffer);
                anyhow::Error::msg(e)
            })?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            Ok(Self {
                gl,
                texture,
                framebuffer,
            })
        }
    }

    fn attach(&self) -> Result<()> {
        // SAFETY: both objects were allocated in the guarded context.
        unsafe {
            self.gl
                .bind_framebuffer(glow::FRAMEBUFFER, Some(self.framebuffer));
            self.gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(self.texture),
                0,
            );
            ensure!(
                self.gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE
                    && self.gl.get_error() == glow::NO_ERROR,
                "Invalid graphics framebuffer."
            );
        }
        Ok(())
    }
}

impl Drop for Target<'_> {
    fn drop(&mut self) {
        // SAFETY: the current context guard outlives every target.
        unsafe {
            self.gl.delete_framebuffer(self.framebuffer);
            self.gl.delete_texture(self.texture);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn source() -> AcceleratedPaintInfo {
        let mut info = AcceleratedPaintInfo {
            format: ColorType::BGRA_8888,
            plane_count: 1,
            modifier: 0x1234_5678_89ab_cdef,
            ..Default::default()
        };
        info.extra.coded_size = cef::Size {
            width: 911,
            height: 517,
        };
        info.planes[0].stride = 3840;
        info.planes[0].fd = 17;
        info
    }

    #[test]
    fn imports_native_bgra_with_all_modifier_bits() {
        let mut info = source();
        assert_eq!(
            attributes(&info).unwrap(),
            [
                0x3057,
                911,
                0x3056,
                517,
                0x3271,
                0x34325241,
                0x3272,
                17,
                0x3273,
                0,
                0x3274,
                3840,
                0x3443,
                0x89ab_cdef,
                0x3444,
                0x1234_5678,
                egl::ATTRIB_NONE
            ]
        );
        info.modifier = INVALID_MODIFIER;
        info.format = ColorType::RGBA_8888;
        let entries = attributes(&info).unwrap();
        assert_eq!(entries[5], 0x34324241);
        assert_eq!(entries.len(), 13);
    }
    #[test]
    fn rejects_invalid_extents_or_planes_before_import() {
        let mut info = source();
        info.extra.coded_size.width = -1;
        assert!(attributes(&info).is_err());
        let mut info = source();
        info.plane_count = 5;
        assert!(attributes(&info).is_err());
        info.plane_count = 2;
        assert!(attributes(&info).is_err());
        info.planes[1].stride = 128;
        info.planes[1].fd = 18;
        assert!(attributes(&info).is_ok());
        info.planes[1].offset = u64::MAX;
        assert!(attributes(&info).is_err());
    }
}
