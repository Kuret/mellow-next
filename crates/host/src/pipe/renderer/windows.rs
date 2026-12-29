//! Read the process token only after checking membership of the profile's
//! private job. No impersonation or administrative rights are required.
use super::{Process, RendererStatus};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Security::{
        GetTokenInformation, IsTokenRestricted, SECURITY_MANDATORY_LABEL_AUTHORITY,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel, TokenIsAppContainer,
    },
    System::Threading::OpenProcessToken,
};

#[repr(C)]
struct Label {
    header: TOKEN_MANDATORY_LABEL,
    sid: [u8; 80],
}

fn mandatory_level(data: &[u8]) -> Option<u32> {
    // An integrity SID has revision 1, the mandatory label authority and
    // exactly one subauthority (the integrity RID).
    if data.get(..2)? != [1, 1] || data.get(2..8)? != SECURITY_MANDATORY_LABEL_AUTHORITY.Value {
        return None;
    }
    Some(u32::from_le_bytes(data.get(8..12)?.try_into().ok()?))
}

fn integrity(token: &OwnedHandle) -> Option<u32> {
    let mut buffer = Label {
        header: TOKEN_MANDATORY_LABEL::default(),
        sid: [0; 80],
    };
    let mut written = 0;
    // SAFETY: The first field is the exact aligned label required by the
    // API. The remaining bytes provide space for the variable-length SID.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            (&raw mut buffer).cast(),
            size_of::<Label>() as u32,
            &mut written,
        )
    };
    if ok == 0 || written as usize > size_of::<Label>() {
        return None;
    }
    // Never dereference a returned pointer. Only read bytes in the known
    // buffer and within the reported length of the result.
    let base = buffer.sid.as_ptr().addr();
    let offset = buffer.header.Label.Sid.addr().checked_sub(base)?;
    let len = (written as usize).checked_sub(std::mem::offset_of!(Label, sid))?;
    mandatory_level(buffer.sid.get(offset..len)?)
}

fn app_container(token: &OwnedHandle) -> Option<bool> {
    let mut flag = 0u32;
    let mut written = 0;
    // SAFETY: TokenIsAppContainer returns a DWORD. The token is the primary
    // token of a process in our job, never an impersonation token.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenIsAppContainer,
            (&raw mut flag).cast(),
            size_of::<u32>() as u32,
            &mut written,
        )
    };
    (ok != 0 && written == size_of::<u32>() as u32).then_some(flag != 0)
}

pub(super) fn observe(child: &Process, pid: u32) -> Option<RendererStatus> {
    let renderer = child.renderer_member(pid)?;
    let mut raw = std::ptr::null_mut();
    // SAFETY: The owned process handle remains valid. Request only a query
    // handle without modifying the process or its access token.
    if unsafe { OpenProcessToken(renderer.as_raw_handle(), TOKEN_QUERY, &mut raw) } == 0
        || raw.is_null()
    {
        return None;
    }
    // SAFETY: OpenProcessToken succeeded and returned a new owned handle.
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    Some(RendererStatus::Windows {
        integrity: integrity(&token)?,
        // SAFETY: IsTokenRestricted only reads the token.
        restricted: unsafe { IsTokenRestricted(token.as_raw_handle()) } != 0,
        container: app_container(&token)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_complete_integrity_sid_yields_a_level() {
        let mut bytes = [1, 1, 0, 0, 0, 0, 0, 16, 0, 0x10, 0, 0];
        assert_eq!(mandatory_level(&bytes), Some(4096));
        assert_eq!(mandatory_level(&bytes[..11]), None);
        bytes[7] = 5;
        assert_eq!(mandatory_level(&bytes), None);
        bytes[7] = 16;
        bytes[1] = 0;
        assert_eq!(mandatory_level(&bytes), None);
    }
}
