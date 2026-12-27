//! Compatibility path for callers without texture import support. Only
//! explicitly linear buffers are CPU-readable. Never expose row padding.
use super::{ABGR, DmaBuffer};
use crate::Frame;
use anyhow::{Result, ensure};
use rustix::{
    io::retry_on_intr,
    ioctl::{self, opcode},
    mm::{MapFlags, ProtFlags, mmap, munmap},
};
use std::ffi::c_void;

const READ: u64 = 1;
const END: u64 = 4;
type SyncBuffer = ioctl::Setter<{ opcode::write::<u64>(b'b', 0) }, u64>;

fn sync(frame: &DmaBuffer, flags: u64) -> Result<()> {
    // SAFETY: Linux DMA_BUF_IOCTL_SYNC takes a dma_buf_sync containing
    // one u64 flags field. No user pointer is encoded in it.
    retry_on_intr(|| unsafe { ioctl::ioctl(&frame.fd, SyncBuffer::new(flags)) })?;
    Ok(())
}

struct Mapping(*mut c_void, usize);
impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: this is the single owning guard for the mmap below.
        unsafe {
            let _ = munmap(self.0, self.1);
        }
    }
}

impl DmaBuffer {
    pub fn readback(&self) -> Result<Frame> {
        let layout = self.layout();
        ensure!(
            layout.modifier == 0,
            "A tiled graphics buffer requires GPU import."
        );
        let size = layout.size;
        let length = layout.validate()? as usize;
        let row = (size.width() * 4) as usize;
        let mut pixels = vec![0u8; row * size.height() as usize];
        // SAFETY: this immutable driver's allocation was checked against
        // the layout length. Start CPU access before reading a single row.
        // GPU writes have finished and the owning helper never reuses it.
        let map = Mapping(
            unsafe {
                mmap(
                    std::ptr::null_mut(),
                    length,
                    ProtFlags::READ,
                    MapFlags::SHARED,
                    &self.fd,
                    0,
                )?
            },
            length,
        );
        sync(self, READ)?;
        for (index, out) in pixels.chunks_exact_mut(row).enumerate() {
            let offset = layout.offset as usize + index * layout.stride as usize;
            // SAFETY: layout.validate checked the final row and stride.
            // Copy initialized pixels only, without viewing padding as bytes.
            unsafe {
                std::ptr::copy_nonoverlapping(map.0.cast::<u8>().add(offset), out.as_mut_ptr(), row)
            };
        }
        sync(self, READ | END)?;
        drop(map);
        if layout.format == ABGR {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        Ok(Frame { size, pixels })
    }
}
