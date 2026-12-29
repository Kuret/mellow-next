use rustix::{
    io::Errno,
    net::{
        AddressFamily, RecvFlags, SocketFlags, SocketType, bind, netlink::SocketAddrNetlink,
        recvfrom, socket_with,
    },
};
use std::os::fd::OwnedFd;

pub(super) struct Routes(OwnedFd);

impl Routes {
    pub(super) fn open() -> Option<Self> {
        // linux/rtnetlink.h: RTMGRP_LINK, IPv4/IPv6 IFADDR and ROUTE.
        const GROUPS: u32 = 0x01 | 0x10 | 0x40 | 0x100 | 0x400;
        let socket = socket_with(
            AddressFamily::NETLINK,
            SocketType::DGRAM,
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            None,
        )
        .ok()?;
        bind(&socket, &SocketAddrNetlink::new(0, GROUPS)).ok()?;
        Some(Self(socket))
    }

    pub(super) fn changed(&mut self) -> bool {
        let mut changed = false;
        // Only accept kernel events. We need neither the addresses nor the
        // names in the datagram. Bound the work on a busy container host.
        for _ in 0..32 {
            match recvfrom(&self.0, &mut [0u8; 1], RecvFlags::DONTWAIT) {
                Ok((_, _, Some(addr))) => {
                    changed |= SocketAddrNetlink::try_from(addr).is_ok_and(|a| a.pid() == 0);
                }
                Err(Errno::NOBUFS) => return true,
                _ => break,
            }
        }
        changed
    }
}
