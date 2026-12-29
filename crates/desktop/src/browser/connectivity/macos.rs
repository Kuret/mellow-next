use rustix::{
    io::{Errno, ioctl_fioclex, ioctl_fionbio},
    net::{AddressFamily, RecvFlags, SocketType, recv, socket},
};
use std::os::fd::OwnedFd;

pub(super) struct Routes(OwnedFd);

impl Routes {
    pub(super) fn open() -> Option<Self> {
        let socket = socket(AddressFamily::ROUTE, SocketType::RAW, None).ok()?;
        ioctl_fioclex(&socket).ok()?;
        ioctl_fionbio(&socket, true).ok()?;
        Some(Self(socket))
    }

    pub(super) fn changed(&mut self) -> bool {
        let mut changed = false;
        for _ in 0..32 {
            // XNU net/route.h starts each routing message with a 16-bit
            // length, the version and the type. Ignore route lookups.
            let mut header = [0u8; 4];
            match recv(&self.0, &mut header, RecvFlags::DONTWAIT) {
                Ok((4, _)) if header[2] == 5 => {
                    // ADD, DELETE, CHANGE, NEWADDR, DELADDR, IFINFO, IFINFO2.
                    changed |= matches!(header[3], 1..=3 | 12..=14 | 18);
                }
                Ok(_) => (),
                Err(Errno::NOBUFS) => return true,
                Err(_) => break,
            }
        }
        changed
    }
}
