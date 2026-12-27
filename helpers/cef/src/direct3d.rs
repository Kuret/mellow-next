//! Hold the D3D device for one profile, across views. CEF's shared texture
//! handle is borrowed only while processing this paint callback.
use anyhow::{Result, ensure};
use cef::{AcceleratedPaintInfo, ColorType};
use mellow_surface::{
    Size,
    direct3d::{Reader, SharedImage, probe},
};
use std::{
    os::windows::io::BorrowedHandle,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) enum Capture {
    Texture(SharedImage),
    Bytes(Vec<u8>),
}

#[derive(Default)]
pub(super) struct Graphics {
    ready: OnceLock<bool>,
    readback: AtomicBool,
    reader: Mutex<Reader>,
}

impl Graphics {
    pub fn available(&self) -> bool {
        *self.ready.get_or_init(|| match probe() {
            Ok(()) => true,
            Err(error) => {
                eprintln!("Direct3D texture sharing unavailable. {error}");
                false
            }
        })
    }

    pub fn capture(&self, info: &AcceleratedPaintInfo, view: Option<Size>) -> Result<Capture> {
        ensure!(
            matches!(info.format, ColorType::BGRA_8888 | ColorType::RGBA_8888),
            "Unknown Chromium texture format."
        );
        let raw = info.shared_texture_handle;
        ensure!(
            !raw.is_null() && (raw as isize) > 0,
            "Missing Chromium texture."
        );
        // SAFETY: CEF owns this live NT handle throughout OnAcceleratedPaint.
        // Neither the reader nor any of its results retains it.
        let handle = unsafe { BorrowedHandle::borrow_raw(raw) };
        let mut reader = self.reader.lock().unwrap();
        if let Some(size) = view
            && !self.readback.load(Ordering::Acquire)
        {
            match reader.export(handle, size) {
                Ok(shared) => return Ok(Capture::Texture(shared)),
                Err(error) => {
                    // A driver can allow our probe and reject sharing at
                    // the current viewport size. Keep the page interactive.
                    self.readback.store(true, Ordering::Release);
                    eprintln!("Using Chromium frame readback. {error}");
                }
            }
        }
        let size = &info.extra.coded_size;
        let bytes = reader.pixels(handle, size.width as u32, size.height as u32)?;
        Ok(Capture::Bytes(bytes))
    }
}
