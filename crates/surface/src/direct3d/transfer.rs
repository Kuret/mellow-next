//! Ownership at the Windows process boundary. The helper keeps a short
//! queue of NT handles. The host duplicates each one from the particular
//! child it launched, then acknowledges the contiguous prefix. A handle
//! value received on the pipe is never used as a host-local handle.

use super::SharedImage;
use crate::Size;
use anyhow::{Result, ensure};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    num::NonZeroU64,
    os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle},
};
use windows::Win32::{
    Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE},
    System::Threading::GetCurrentProcess,
};

const IN_FLIGHT: usize = 3;

#[derive(Clone, Copy)]
pub struct Offer {
    index: NonZeroU64,
    size: Size,
    value: u64,
}

impl Offer {
    pub fn write(&self, out: &mut impl Write) -> Result<()> {
        out.write_all(&self.index.get().to_le_bytes())?;
        out.write_all(&self.size.width().to_le_bytes())?;
        out.write_all(&self.size.height().to_le_bytes())?;
        out.write_all(&self.value.to_le_bytes())?;
        Ok(())
    }

    pub fn read(input: &mut impl Read) -> Result<Self> {
        let mut bytes = [0; 24];
        input.read_exact(&mut bytes)?;
        let index = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        let width = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let height = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
        let value = u64::from_le_bytes(bytes[16..].try_into().unwrap());
        let size = Size::new(width, height);
        // NT object handles fit in 32 bits on both 32- and 64-bit Windows.
        // Never allow pseudo handles (including the current process/thread).
        ensure!(
            size.pair() == (width as i32, height as i32) && (1..=i32::MAX as u64).contains(&value),
            "Invalid shared frame."
        );
        Ok(Self {
            index: NonZeroU64::new(index)
                .ok_or_else(|| anyhow::anyhow!("Invalid frame number."))?,
            size,
            value,
        })
    }
}

/// Helper side. Keep the handle alive until it has been duplicated.
#[derive(Default)]
pub struct Exports {
    last: u64,
    held: VecDeque<(NonZeroU64, SharedImage)>,
}

impl Exports {
    /// A slow reader must not consume unbounded GPU memory. The writer
    /// can fall back to a normal frame for this image if the queue fills.
    pub fn offer(&mut self, image: SharedImage) -> Result<Offer, SharedImage> {
        if self.held.len() >= IN_FLIGHT || self.last == u64::MAX {
            return Err(image);
        }
        let value = image.handle.as_raw_handle() as usize as u64;
        if !(1..=i32::MAX as u64).contains(&value) {
            return Err(image);
        }
        self.last += 1;
        let index = NonZeroU64::new(self.last).unwrap();
        let size = image.size;
        self.held.push_back((index, image));
        Ok(Offer { index, size, value })
    }

    pub fn acknowledge(&mut self, through: NonZeroU64) -> bool {
        if through.get() > self.last || self.held.front().is_none_or(|(index, _)| *index > through)
        {
            return false;
        }
        while self
            .held
            .front()
            .is_some_and(|(index, _)| *index <= through)
        {
            self.held.pop_front();
        }
        true
    }
}

/// Host side. No API in the helper needs the host process handle or PID.
pub struct Imports {
    child: OwnedHandle,
    fallback: super::Readback,
    last: u64,
    receipt: Option<NonZeroU64>,
}

impl Imports {
    pub fn new(child: &std::process::Child) -> Result<Self> {
        Ok(Self::from_process(child.as_handle().try_clone_to_owned()?))
    }

    /// The caller must identify the broker in its own helper job. A
    /// launcher process need not be the process that owns the textures.
    pub fn from_process(child: OwnedHandle) -> Self {
        Self {
            child,
            fallback: Default::default(),
            last: 0,
            receipt: None,
        }
    }

    pub fn receive(&mut self, offer: Offer) -> Result<SharedImage> {
        ensure!(
            self.last.checked_add(1) == Some(offer.index.get()),
            "Unexpected shared frame number."
        );
        let mut local = HANDLE::default();
        // SAFETY: the source is relative to our own child process object.
        // The helper retains its handle until the receipt. Duplicate only
        // into this process, without inheritance or source close.
        unsafe {
            DuplicateHandle(
                HANDLE(self.child.as_raw_handle()),
                HANDLE(offer.value as usize as *mut _),
                GetCurrentProcess(),
                &mut local,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )?;
        }
        ensure!(!local.is_invalid(), "Missing shared frame handle.");
        // SAFETY: successful duplicate returned an independent NT handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(local.0) };
        self.last = offer.index.get();
        self.receipt = Some(offer.index);
        Ok(SharedImage {
            size: offer.size,
            fallback: Some(self.fallback.clone()),
            handle,
        })
    }

    pub fn take_receipt(&mut self) -> Option<NonZeroU64> {
        self.receipt.take()
    }
}
