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
        // SAFETY: layout.validate checked the final row and stride. The
        // linear mapping and the fresh output allocation do not overlap.
        unsafe {
            copy_rows(
                map.0.cast::<u8>().add(layout.offset as usize),
                layout.stride as usize,
                &mut pixels,
                row,
            );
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

// SAFETY: for each row in output, source + row * pitch names at least
// row_bytes of initialized pixels. It is disjoint from the destination.
unsafe fn copy_rows(source: *const u8, pitch: usize, output: &mut [u8], row_bytes: usize) {
    // Mapped graphics memory may be write-combining. Streaming loads let
    // the CPU read whole cache lines there instead of many small reads.
    #[cfg(target_arch = "x86_64")]
    if source.addr().is_multiple_of(16)
        && pitch.is_multiple_of(16)
        && std::is_x86_feature_detected!("sse4.1")
    {
        // SAFETY: SSE4.1 is available and all source rows are aligned.
        return unsafe { stream_rows(source, pitch, output, row_bytes) };
    }
    for (index, row) in output.chunks_exact_mut(row_bytes).enumerate() {
        // SAFETY: copy exactly one initialized row, excluding padding.
        unsafe {
            std::ptr::copy_nonoverlapping(source.add(index * pitch), row.as_mut_ptr(), row_bytes);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.1")]
unsafe fn stream_rows(source: *const u8, pitch: usize, output: &mut [u8], row_bytes: usize) {
    use std::arch::x86_64::{_mm_mfence, _mm_storeu_si128, _mm_stream_load_si128};
    // SAFETY: same bounds as copy_rows. Fence the entire transfer on
    // both sides while the DMA-BUF is synchronized for CPU access.
    unsafe {
        _mm_mfence();
        for (index, row) in output.chunks_exact_mut(row_bytes).enumerate() {
            let from = source.add(index * pitch);
            let mut at = 0;
            while at + 16 <= row_bytes {
                let v = _mm_stream_load_si128(from.add(at).cast());
                _mm_storeu_si128(row.as_mut_ptr().add(at).cast(), v);
                at += 16;
            }
            std::ptr::copy_nonoverlapping(from.add(at), row.as_mut_ptr().add(at), row_bytes - at);
        }
        _mm_mfence();
    }
}

#[test]
fn copies_exact_rows_with_odd_pixel_widths_and_unaligned_offsets() {
    #[repr(align(16))]
    struct Aligned([u8; 4096]);
    let input = Aligned(std::array::from_fn(|i| (i % 251) as u8));
    for width in 160..168 {
        let bytes = 4 * width;
        for pitch in [bytes, 684, 704] {
            for offset in [0, 4, 12, 16] {
                let source = &input.0[offset..offset + 3 * pitch + bytes];
                let mut output = vec![255; 4 * bytes + 2];
                // SAFETY: source includes exactly four visible rows, with
                // padding only between them. The destination is separate.
                unsafe {
                    copy_rows(source.as_ptr(), pitch, &mut output[1..=4 * bytes], bytes);
                }
                assert_eq!(output[0], 255);
                assert_eq!(output[4 * bytes + 1], 255);
                for (i, row) in output[1..].chunks_exact(bytes).enumerate() {
                    assert_eq!(row, &source[i * pitch..i * pitch + bytes]);
                }
            }
        }
    }
}
