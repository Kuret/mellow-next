use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    sync::atomic::{AtomicU64, Ordering},
};
use windows_sys::Win32::{
    Foundation::HANDLE,
    NetworkManagement::IpHelper::{
        CancelMibChangeNotify2, MIB_IPFORWARD_ROW2, MIB_NOTIFICATION_TYPE,
        MIB_UNICASTIPADDRESS_ROW, NotifyRouteChange2, NotifyUnicastIpAddressChange,
    },
    Networking::WinSock::AF_UNSPEC,
};

static GENERATION: AtomicU64 = AtomicU64::new(0);

// No references to the window or profile cross into the IP Helper pool.
unsafe extern "system" fn route(
    _: *const c_void,
    _: *const MIB_IPFORWARD_ROW2,
    _: MIB_NOTIFICATION_TYPE,
) {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

unsafe extern "system" fn address(
    _: *const c_void,
    _: *const MIB_UNICASTIPADDRESS_ROW,
    _: MIB_NOTIFICATION_TYPE,
) {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

pub(super) struct Routes {
    generation: u64,
    registrations: Vec<HANDLE>,
}

impl Routes {
    pub(super) fn open() -> Option<Self> {
        let generation = GENERATION.load(Ordering::Relaxed);
        let mut registrations = Vec::new();
        let mut handle = null_mut();
        // SAFETY: Both callbacks and their only state live for the process
        // lifetime. The output pointer is valid for each synchronous call.
        unsafe {
            if NotifyRouteChange2(AF_UNSPEC, Some(route), null(), false, &mut handle) == 0 {
                registrations.push(handle);
            }
            if NotifyUnicastIpAddressChange(AF_UNSPEC, Some(address), null(), false, &mut handle)
                == 0
            {
                registrations.push(handle);
            }
        }
        (!registrations.is_empty()).then_some(Self {
            generation,
            registrations,
        })
    }

    pub(super) fn changed(&mut self) -> bool {
        let previous = self.generation;
        self.generation = GENERATION.load(Ordering::Relaxed);
        self.generation != previous
    }
}

impl Drop for Routes {
    fn drop(&mut self) {
        for handle in self.registrations.drain(..) {
            // SAFETY: Each handle came from a successful registration and
            // is cancelled once on the window thread, never in the callback.
            unsafe { CancelMibChangeNotify2(handle) };
        }
    }
}
