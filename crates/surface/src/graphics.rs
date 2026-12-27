//! Local Linux frame transport. The helper owns each texture independently
//! of CEF. A successful send creates a new file descriptor in the receiver.
//! The sole writer sends this fixed record before the matching stdout marker.
use crate::{Size, ViewId};
use anyhow::{Context as _, Result, ensure};
use rustix::{
    fs::fstat,
    net::{
        RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SendAncillaryBuffer,
        SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
    },
};
use std::{
    io::{IoSlice, IoSliceMut},
    mem::MaybeUninit,
    os::fd::{AsFd, OwnedFd},
};

const LENGTH: usize = 32;
pub const ARGB: u32 = u32::from_le_bytes(*b"AR24");
pub const ABGR: u32 = u32::from_le_bytes(*b"AB24");
const MAX_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Layout {
    pub size: Size,
    pub format: u32,
    pub stride: u32,
    pub offset: u32,
    pub modifier: u64,
}

impl Layout {
    fn validate(self) -> Result<u64> {
        ensure!(
            matches!(self.format, ARGB | ABGR),
            "Unsupported graphics format."
        );
        ensure!(
            self.size.valid() && self.size.factor() == 1.,
            "Invalid pixel extent."
        );
        ensure!(
            self.modifier != 0x00ff_ffff_ffff_ffff,
            "Missing DRM modifier."
        );
        ensure!(
            self.stride >= self.size.width() * 4
                && self.stride <= 65536
                && self.stride.is_multiple_of(4)
                && self.offset.is_multiple_of(4),
            "Invalid graphics layout."
        );
        let end = u64::from(self.offset)
            + u64::from(self.size.height() - 1) * u64::from(self.stride)
            + 4 * u64::from(self.size.width());
        ensure!(end <= MAX_BYTES, "Graphics buffer too large.");
        Ok(end)
    }

    fn header(self, view: ViewId) -> [u8; LENGTH] {
        let fields = [
            view.get(),
            self.size.width(),
            self.size.height(),
            self.format,
            self.stride,
            self.offset,
            self.modifier as u32,
            (self.modifier >> 32) as u32,
        ];
        fields
            .map(u32::to_le_bytes)
            .as_flattened()
            .try_into()
            .unwrap()
    }

    fn decode(bytes: [u8; LENGTH], view: ViewId) -> Result<Self> {
        let fields = bytes.as_chunks::<4>().0;
        let field = |i: usize| u32::from_le_bytes(fields[i]);
        ensure!(field(0) == view.get(), "Unexpected graphics destination.");
        let size = Size::new(field(1), field(2));
        ensure!(
            (size.width(), size.height()) == (field(1), field(2)),
            "Invalid pixel extent."
        );
        Ok(Self {
            size,
            format: field(3),
            stride: field(4),
            offset: field(5),
            modifier: u64::from(field(6)) | (u64::from(field(7)) << 32),
        })
    }
}

/// A single-plane, immutable, driver-allocated image. Only the trusted
/// browser helper creates a new one. Do not construct one from page input.
#[derive(Debug)]
pub struct DmaBuffer {
    layout: Layout,
    fd: OwnedFd,
}

mod readback;

impl DmaBuffer {
    pub fn new(layout: Layout, fd: OwnedFd) -> Result<Self> {
        let end = layout.validate()?;
        let size = u64::try_from(fstat(&fd)?.st_size)?;
        ensure!(
            (end..=MAX_BYTES).contains(&size),
            "Unexpected graphics allocation size."
        );
        Ok(Self { layout, fd })
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn export(&self) -> Result<OwnedFd> {
        Ok(self.fd.try_clone()?)
    }

    pub fn send(&self, stream: impl AsFd, view: ViewId) -> Result<()> {
        let mut storage = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut ancillary = SendAncillaryBuffer::new(&mut storage);
        let fds = [self.fd.as_fd()];
        ensure!(
            ancillary.push(SendAncillaryMessage::ScmRights(&fds)),
            "No space for a graphics file descriptor."
        );
        let bytes = self.layout.header(view);
        let written = sendmsg(
            stream,
            &[IoSlice::new(&bytes)],
            &mut ancillary,
            SendFlags::NOSIGNAL,
        )?;
        ensure!(written == LENGTH, "Short graphics packet.");
        Ok(())
    }

    pub fn receive(stream: impl AsFd, view: ViewId) -> Result<Self> {
        let mut bytes = [0u8; LENGTH];
        let mut storage = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut ancillary = RecvAncillaryBuffer::new(&mut storage);
        // The helper has already sent this record before writing the stdout
        // marker. A broken or stale channel must never block event routing.
        let record = recvmsg(
            stream,
            &mut [IoSliceMut::new(&mut bytes)],
            &mut ancillary,
            RecvFlags::CMSG_CLOEXEC | RecvFlags::DONTWAIT,
        )?;
        ensure!(
            record.bytes == LENGTH
                && !record
                    .flags
                    .intersects(ReturnFlags::CTRUNC | ReturnFlags::TRUNC),
            "Incomplete graphics packet."
        );
        let mut fd = None;
        for message in ancillary.drain() {
            if let RecvAncillaryMessage::ScmRights(files) = message {
                for file in files {
                    ensure!(fd.replace(file).is_none(), "Extra graphics descriptor.");
                }
            } else {
                anyhow::bail!("Unexpected socket metadata.");
            }
        }
        Self::new(
            Layout::decode(bytes, view)?,
            fd.context("Missing graphics descriptor.")?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::{
        fs::{MemfdFlags, ftruncate, memfd_create},
        io::{FdFlags, fcntl_getfd},
    };
    use std::{io::Write, os::unix::net::UnixStream};

    fn sample() -> DmaBuffer {
        let fd = memfd_create("frame", MemfdFlags::CLOEXEC).unwrap();
        ftruncate(&fd, 2097152).unwrap();
        DmaBuffer::new(
            Layout {
                size: Size::new(720, 460),
                format: ARGB,
                stride: 3072,
                offset: 4096,
                modifier: 0x1000_0004_0987_1234,
            },
            fd,
        )
        .unwrap()
    }
    #[test]
    fn received_handle_is_independent_and_close_on_exec() {
        let (a, b) = UnixStream::pair().unwrap();
        let texture = sample();
        let layout = texture.layout();
        let inode = fstat(&texture.fd).unwrap().st_ino;
        for id in [ViewId::MIN, ViewId::MAX] {
            texture.send(&a, id).unwrap();
        }
        drop(texture);
        for id in [ViewId::MIN, ViewId::MAX] {
            let frame = DmaBuffer::receive(&b, id).unwrap();
            assert_eq!(frame.layout(), layout);
            assert_eq!(fstat(&frame.fd).unwrap().st_ino, inode);
            assert!(fcntl_getfd(&frame.fd).unwrap().contains(FdFlags::CLOEXEC));
        }
        assert!(DmaBuffer::receive(&b, ViewId::MIN).is_err());
    }
    #[test]
    fn never_reuses_a_handle_across_views() {
        let (mut a, b) = UnixStream::pair().unwrap();
        let image = sample();
        image.send(&a, ViewId::MIN).unwrap();
        assert!(DmaBuffer::receive(&b, ViewId::MAX).is_err());
        a.write_all(&image.layout().header(ViewId::MAX)).unwrap();
        assert!(DmaBuffer::receive(&b, ViewId::MAX).is_err());
        image.send(&a, ViewId::MAX).unwrap();
        assert!(DmaBuffer::receive(&b, ViewId::MAX).is_ok());
    }
    #[test]
    fn rejects_inconsistent_or_unbounded_layouts() {
        let frame = sample();
        let base = frame.layout();
        for bad in [
            Layout {
                stride: 128,
                ..base
            },
            Layout { format: 0, ..base },
            Layout {
                offset: 1048576,
                ..base
            },
            Layout {
                modifier: 0x00ff_ffff_ffff_ffff,
                ..base
            },
            Layout {
                size: base.size.scaled(2.),
                ..base
            },
            Layout {
                offset: u32::MAX,
                ..base
            },
        ] {
            assert!(DmaBuffer::new(bad, frame.export().unwrap()).is_err());
        }
        let mut bytes = base.header(ViewId::MIN);
        bytes[4..8].copy_from_slice(&0u32.to_le_bytes());
        assert!(Layout::decode(bytes, ViewId::MIN).is_err());
    }
}
