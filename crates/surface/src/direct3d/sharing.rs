//! Copy into one private, non-inheritable NT resource per frame. Never recycle
//! a shared allocation across pages. Chromium is free to reuse the original
//! input immediately when OnAcceleratedPaint returns.
use super::*;
use crate::{Frame, Size};
use std::{
    os::windows::io::{AsHandle, FromRawHandle, OwnedHandle},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{S_FALSE, S_OK},
    Graphics::Dxgi::{
        DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIKeyedMutex, IDXGIResource1,
    },
};

const READY: u64 = 1;
const FLAGS: u32 =
    (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0) as u32;

pub struct SharedImage {
    pub(super) size: Size,
    pub(super) handle: OwnedHandle,
    pub(super) fallback: Option<super::Readback>,
}

impl SharedImage {
    pub fn size(&self) -> Size {
        self.size
    }

    pub fn readback(&self) -> Result<Frame> {
        if let Some(reader) = &self.fallback {
            return self.read(&mut reader.lock().unwrap());
        }
        self.read(&mut Reader::default())
    }

    fn read(&self, reader: &mut Reader) -> Result<Frame> {
        let size = self.size;
        let pixels = reader.with_input(
            self.handle.as_handle(),
            size.width(),
            size.height(),
            |gpu, input, channels| {
                let _key = Access::read(input)?;
                gpu.read(input, channels)
            },
        )?;
        Ok(Frame { size, pixels })
    }

    /// Keep a private copy for the atlas. Opening a resource and acquiring
    /// its key must both succeed before any commands use it. A different
    /// adapter can fall back to a readback on the original device.
    ///
    /// # Safety
    /// The caller must exclusively own the device's immediate context while
    /// importing. Other threads may use the device, but not that context.
    pub unsafe fn import(&self, device: &ID3D11Device) -> Result<ID3D11Texture2D> {
        let shared = HANDLE(self.handle.as_raw_handle());
        let opener: ID3D11Device1 = device.cast()?;
        // SAFETY: the owned NT handle remains open until the caller is done.
        let input: ID3D11Texture2D = unsafe { opener.OpenSharedResource1(shared)? };
        let desc = describe(&input);
        let channels = validate(&desc, self.size.width(), self.size.height())?;
        let _key = Access::read(&input)?;
        let dest = texture(device, &target(&desc, channels, false))?;
        // SAFETY: matching resources on the caller's device. Only the renderer
        // thread operates this immediate context. No source pixels change.
        unsafe {
            let context = device.GetImmediateContext()?;
            context.CopyResource(&dest, &input);
            context.Flush();
            device.GetDeviceRemovedReason()?;
        }
        Ok(dest)
    }
}

/// A source can be read again after graphics-device loss. Each reader
/// returns the key to READY, even if a copy fails.
struct Access {
    mutex: Option<IDXGIKeyedMutex>,
}

impl Access {
    fn new(texture: &ID3D11Texture2D, key: u64) -> Result<Self> {
        let mutex: IDXGIKeyedMutex = texture.cast()?;
        // SAFETY: the COM reference owns the vtable. Test the exact HRESULT.
        // WAIT_TIMEOUT and WAIT_ABANDONED are nonnegative, so Result<()> from
        // the generated AcquireSync wrapper cannot distinguish them from S_OK.
        let status = unsafe { (mutex.vtable().AcquireSync)(mutex.as_raw(), key, 0) };
        ensure!(
            status == S_OK,
            "Direct3D keyed mutex unavailable ({status:?})."
        );
        Ok(Self { mutex: Some(mutex) })
    }

    fn release(&mut self) -> Result<()> {
        if let Some(mutex) = self.mutex.take() {
            // SAFETY: this guard was created only for an acquired key.
            unsafe { mutex.ReleaseSync(READY) }?;
        }
        Ok(())
    }

    fn read(texture: &ID3D11Texture2D) -> Result<Self> {
        let desc = describe(texture);
        ensure!(
            desc.MiscFlags & FLAGS == FLAGS,
            "Missing Direct3D keyed mutex."
        );
        Self::new(texture, READY)
    }
}

impl Drop for Access {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

fn target(desc: &D3D11_TEXTURE2D_DESC, channels: Channels, shared: bool) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Format: match channels {
            Channels::Bgra => DXGI_FORMAT_B8G8R8A8_UNORM,
            Channels::Rgba => DXGI_FORMAT_R8G8B8A8_UNORM,
        },
        MiscFlags: if shared { FLAGS } else { 0 },
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        Usage: D3D11_USAGE_DEFAULT,
        CPUAccessFlags: 0,
        ..*desc
    }
}

impl Device {
    // A flush alone only submits the copy. The CEF source is borrowed and
    // unkeyed, so wait for the GPU event before giving the source back.
    pub(super) fn finish_copy(
        &self,
        output: &ID3D11Texture2D,
        input: &ID3D11Texture2D,
    ) -> Result<()> {
        let mut query = None;
        let event = D3D11_QUERY_DESC {
            Query: D3D11_QUERY_EVENT,
            MiscFlags: 0,
        };
        // SAFETY: valid descriptor and one output slot for the event.
        unsafe { self.device.CreateQuery(&event, Some(&mut query))? };
        let query = query.context("Missing Direct3D event query.")?;
        let commands = &self.commands;
        // SAFETY: both resources have the same validated extent and format
        // family. An EVENT query only needs End, and this context is local.
        unsafe {
            commands.CopyResource(output, input);
            commands.End(&query);
            commands.Flush();
        }
        let deadline = Instant::now() + Duration::from_millis(250);
        loop {
            // SAFETY: GetData permits null and size zero for a status check.
            // As with AcquireSync, preserve S_FALSE instead of using .ok().
            let status = unsafe {
                (commands.vtable().GetData)(
                    commands.as_raw(),
                    query.as_raw(),
                    std::ptr::null_mut(),
                    0,
                    D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
                )
            };
            if status == S_OK {
                return Ok(());
            }
            ensure!(status == S_FALSE, "Direct3D copy failed ({status:?}).");
            ensure!(Instant::now() < deadline, "Direct3D copy timed out.");
            std::thread::yield_now();
        }
    }

    pub(super) fn export(
        &self,
        input: &ID3D11Texture2D,
        channels: Channels,
        size: Size,
    ) -> Result<SharedImage> {
        let desc = describe(input);
        ensure!(
            size.factor() == 1.0
                && size.valid()
                && validate(&desc, size.width(), size.height())? == channels,
            "Unexpected Direct3D frame extent."
        );
        let output = texture(&self.device, &target(&desc, channels, true))?;
        let mut key = Access::new(&output, 0)?;
        let resource = output.cast::<IDXGIResource1>()?;
        let access = DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0;
        // SAFETY: no name or inheritable security attributes. Create exactly
        // one NT handle and transfer ownership to OwnedHandle immediately.
        let raw =
            unsafe { resource.CreateSharedHandle(None, access, windows::core::PCWSTR::null())? };
        ensure!(!raw.is_invalid(), "Missing Direct3D texture handle.");
        // SAFETY: the successful call returned a new, non-null NT handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw.0) };
        self.finish_copy(&output, input)?;
        key.release()?;
        Ok(SharedImage {
            size,
            handle,
            fallback: None,
        })
    }
}

impl Reader {
    /// Copy a borrowed callback resource to a new texture. A caller that cannot
    /// export may read the same callback resource before returning it to CEF.
    pub fn export(&mut self, source: BorrowedHandle<'_>, size: Size) -> Result<SharedImage> {
        self.with_input(
            source,
            size.width(),
            size.height(),
            |gpu, input, channels| gpu.export(input, channels, size),
        )
    }
}

/// Probe the entire route before enabling accelerated paint for a profile.
/// Drivers without keyed NT resources must still be able to browse.
pub fn probe() -> Result<()> {
    let gpu = Device::new(None)?;
    let size = Size::new(197, 149);
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.width(),
        Height: size.height(),
        MipLevels: 1,
        ArraySize: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let input = texture(&gpu.device, &target(&desc, Channels::Bgra, false))?;
    let pixels = (0..size.height())
        .flat_map(|y| (0..size.width()).flat_map(move |x| [x as u8, 41, y as u8, 255]))
        .collect::<Vec<_>>();
    // SAFETY: tightly packed test pixels for the one complete subresource.
    unsafe {
        gpu.commands
            .UpdateSubresource(&input, 0, None, pixels.as_ptr().cast(), size.width() * 4, 0)
    };
    let shared = gpu.export(&input, Channels::Bgra, size)?;
    let device = Device::new(None)?;
    // SAFETY: only this thread owns the new device.
    let imported = unsafe { shared.import(&device.device)? };
    ensure!(
        device.read(&imported, Channels::Bgra)? == pixels && shared.readback()?.pixels == pixels,
        "Direct3D shared frame differs from its source."
    );
    Ok(())
}
