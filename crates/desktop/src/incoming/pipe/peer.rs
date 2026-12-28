//! Only hand web addresses to a launcher from this installation and user.
use std::{
    ffi::OsString,
    io,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::HANDLE,
    Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
    System::{
        Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId},
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
};

pub(super) fn client(pipe: HANDLE) -> io::Result<()> {
    let mut pid = 0;
    // SAFETY: The caller holds the connected server handle for this call.
    if unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    verify(pid)
}

pub(super) fn server(pipe: HANDLE) -> io::Result<u32> {
    let mut pid = 0;
    // SAFETY: The caller holds the connected client handle for this call.
    if unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    verify(pid)?;
    Ok(pid)
}

fn verify(pid: u32) -> io::Result<()> {
    // SAFETY: OpenProcess returns null on failure, otherwise a handle we own.
    let process = unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        OwnedHandle::from_raw_handle(raw)
    };
    // SAFETY: Pseudo-handle for this process. Never close it.
    let current = unsafe { GetCurrentProcess() };
    let other = process.as_raw_handle();
    let user = account(current)?;
    let peer = account(other)?;
    // SAFETY: Both buffers contain complete TOKEN_USER structures from
    // GetTokenInformation, with embedded SIDs that live until this returns.
    let matches = unsafe {
        let a = &*user.as_ptr().cast::<TOKEN_USER>();
        let b = &*peer.as_ptr().cast::<TOKEN_USER>();
        EqualSid(a.User.Sid, b.User.Sid) != 0
    };
    if !matches || executable(current)? != executable(other)? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn account(process: HANDLE) -> io::Result<Box<[usize]>> {
    let mut raw = null_mut();
    // SAFETY: A successful OpenProcessToken initializes an owned handle.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    // TOKEN_USER is pointer-aligned. Keep the allocation stable because the
    // SID pointer returned by Windows points into the same allocation.
    let mut data = vec![0usize; 64].into_boxed_slice();
    let mut written = 0;
    // SAFETY: The allocation matches the byte count; failure (including a
    // short buffer) is propagated before any access to the SID.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            data.as_mut_ptr().cast(),
            std::mem::size_of_val(&*data) as u32,
            &mut written,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(data)
}

fn executable(process: HANDLE) -> io::Result<PathBuf> {
    let mut name = vec![0u16; 32768];
    let mut count = name.len() as u32;
    // SAFETY: This buffer is valid for count wide characters.
    if unsafe { QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut count) } == 0 {
        return Err(io::Error::last_os_error());
    }
    PathBuf::from(OsString::from_wide(&name[..count as usize])).canonicalize()
}
