//! D3D11 textures from the Chromium helper. A CEF handle belongs to the
//! callback, so it is only borrowed for one copy. Never cache its contents
//! or pass it to the browser. The immediate context stays on its own thread.

use anyhow::{Context as _, Result, ensure};
use std::os::windows::io::{AsRawHandle, BorrowedHandle};
use windows::{
    Win32::{
        Foundation::{HANDLE, HMODULE, LUID},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN},
            Direct3D11::*,
            Dxgi::{Common::*, CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4},
        },
    },
    core::Interface,
};

struct Device {
    adapter: Option<LUID>,
    device: ID3D11Device1,
    commands: ID3D11DeviceContext,
}

/// One CEF profile owns this reader and drops it before CEF shutdown. A
/// thread-local destructor could otherwise join driver threads under the
/// Windows loader lock.
#[derive(Default)]
pub struct Reader {
    factory: Option<IDXGIFactory4>,
    use_default: bool,
    gpu: Option<Device>,
}

// Only callers requesting pixels use this device. Share it across successive
// frames on the same connection. Never hold a reference to the sender.
type Readback = std::sync::Arc<std::sync::Mutex<Reader>>;

impl Reader {
    fn adapter(&mut self, handle: HANDLE) -> Result<Option<LUID>> {
        if self.use_default {
            return Ok(None);
        }
        // SAFETY: the calling thread owns the factory. Recreate it after
        // a driver or display change. DXGI just borrows this NT handle.
        unsafe {
            if self
                .factory
                .as_ref()
                .is_none_or(|factory| !factory.IsCurrent().as_bool())
            {
                self.factory = Some(CreateDXGIFactory1()?);
            }
            match self
                .factory
                .as_ref()
                .unwrap()
                .GetSharedResourceAdapterLuid(handle)
            {
                Ok(luid) => Ok(Some(luid)),
                Err(error) if error.code() == windows::Win32::Foundation::E_NOTIMPL => {
                    // With no adapter lookup, try the default device. DXGI
                    // still refuses to open incompatible shared resources.
                    self.use_default = true;
                    Ok(None)
                }
                Err(error) => Err(error.into()),
            }
        }
    }
}

fn dimensions(width: u32, height: u32) -> Result<()> {
    // Drop-down lists and other popups can be smaller than a page.
    ensure!(
        (1..=4096).contains(&width) && (1..=2560).contains(&height),
        "Invalid Direct3D image size."
    );
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Channels {
    Bgra,
    Rgba,
}

fn validate(desc: &D3D11_TEXTURE2D_DESC, width: u32, height: u32) -> Result<Channels> {
    dimensions(width, height)?;
    ensure!(
        (desc.Width, desc.Height) == (width, height)
            && desc.SampleDesc.Count == 1
            && desc.SampleDesc.Quality == 0
            && desc.MipLevels == 1
            && desc.ArraySize == 1,
        "Unexpected Direct3D texture layout."
    );
    match desc.Format {
        DXGI_FORMAT_B8G8R8A8_UNORM
        | DXGI_FORMAT_B8G8R8A8_TYPELESS
        | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => Ok(Channels::Bgra),
        DXGI_FORMAT_R8G8B8A8_UNORM
        | DXGI_FORMAT_R8G8B8A8_TYPELESS
        | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => Ok(Channels::Rgba),
        _ => anyhow::bail!("Unsupported Direct3D pixel format."),
    }
}

fn describe(texture: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: the live texture writes one complete descriptor.
    unsafe { texture.GetDesc(&mut desc) };
    desc
}

fn texture(device: &ID3D11Device, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D> {
    let mut created = None;
    // SAFETY: no initial data, and the output is valid for one COM reference.
    unsafe { device.CreateTexture2D(desc, None, Some(&mut created)) }?;
    created.context("Missing Direct3D texture.")
}

impl Reader {
    fn with_input<T>(
        &mut self,
        source: BorrowedHandle<'_>,
        width: u32,
        height: u32,
        consume: impl FnOnce(&Device, &ID3D11Texture2D, Channels) -> Result<T>,
    ) -> Result<T> {
        dimensions(width, height)?;
        let handle = HANDLE(source.as_raw_handle());
        // Chromium can use a different GPU than the foreground window. Match
        // the adapter for this handle before opening the texture.
        let adapter = self.adapter(handle)?;
        let current = &mut self.gpu;
        if current.as_ref().is_none_or(|gpu| {
            gpu.adapter != adapter ||
            // SAFETY: the device owns a valid COM interface.
            unsafe { gpu.device.GetDeviceRemovedReason().is_err() }
        }) {
            *current = Some(Device::new(adapter)?);
        }
        let gpu = current.as_ref().unwrap();
        // SAFETY: re-open the borrowed handle for this callback alone.
        let input: ID3D11Texture2D = unsafe { gpu.device.OpenSharedResource1(handle)? };
        let channels = validate(&describe(&input), width, height)?;
        consume(gpu, &input, channels)
    }

    /// Read one borrowed CEF texture into a tightly packed BGRA frame.
    pub fn pixels(
        &mut self,
        source: BorrowedHandle<'_>,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        self.with_input(source, width, height, |gpu, input, channels| {
            gpu.read(input, channels)
        })
    }
}

impl Device {
    fn new(adapter: Option<LUID>) -> Result<Self> {
        let (mut device, mut commands) = (None, None);
        // SAFETY: use the adapter selected by DXGI. None requests the default
        // hardware adapter. Query only the standard feature levels.
        unsafe {
            let selected: Option<IDXGIAdapter> = if let Some(id) = adapter {
                Some(CreateDXGIFactory1::<IDXGIFactory4>()?.EnumAdapterByLuid(id)?)
            } else {
                None
            };
            D3D11CreateDevice(
                selected.as_ref(),
                if selected.is_some() {
                    D3D_DRIVER_TYPE_UNKNOWN
                } else {
                    D3D_DRIVER_TYPE_HARDWARE
                },
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut commands),
            )?;
        }
        Ok(Self {
            adapter,
            device: device.context("Missing Direct3D device.")?.cast()?,
            commands: commands.context("Missing Direct3D context.")?,
        })
    }

    fn read(&self, input: &ID3D11Texture2D, channels: Channels) -> Result<Vec<u8>> {
        let desc = describe(input);
        let staging = texture(
            &self.device,
            &D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
                BindFlags: 0,
                ..desc
            },
        )?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both resources belong to this device with identical
        // dimensions and format. The blocking map waits for the GPU copy.
        unsafe {
            self.commands.CopyResource(&staging, input);
            self.commands
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }
        // SAFETY: keep the staging resource mapped while copying. No slice
        // includes uninitialized padding at the end of a row.
        let result = unsafe { packed(&mapped, desc.Width, desc.Height, channels) };
        // SAFETY: paired with the successful map, even on a bad pitch.
        unsafe { self.commands.Unmap(&staging, 0) };
        result
    }
}

// SAFETY: caller supplies a readable map of at least height rows containing
// width pixels of 4 bytes each. The actual row pitch is checked below.
unsafe fn packed(
    map: &D3D11_MAPPED_SUBRESOURCE,
    width: u32,
    height: u32,
    channels: Channels,
) -> Result<Vec<u8>> {
    dimensions(width, height)?;
    let (row, stride) = (width as usize * 4, map.RowPitch as usize);
    ensure!(
        !map.pData.is_null() && (row..=65536).contains(&stride),
        "Invalid Direct3D row pitch."
    );
    let mut bytes = Vec::with_capacity(row * height as usize);
    for y in 0..height as usize {
        // SAFETY: row <= stride, with a bounded offset into the live map.
        let line =
            unsafe { std::slice::from_raw_parts(map.pData.cast::<u8>().add(stride * y), row) };
        bytes.extend_from_slice(line);
    }
    if channels == Channels::Rgba {
        for pixel in bytes.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
    }
    Ok(bytes)
}

mod sharing;
mod transfer;
pub use sharing::{SharedImage, probe};
pub use transfer::{Exports, Imports, Offer};

#[cfg(test)]
mod tests;
