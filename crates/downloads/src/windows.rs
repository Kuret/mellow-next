//! Ask Attachment Services to apply the system's download policy before
//! publishing the file. The call may invoke a scanner or remove the file.
use super::{Path, Result, SaveError};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Shell::{AttachmentServices, IAttachmentExecute},
    },
    core::{GUID, HSTRING},
};

pub(super) fn attach(path: &Path, origin: &str, name: &str) -> Result<()> {
    // GPUI's worker may already be in a different apartment.
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("mellow-attachment".into())
            .spawn_scoped(scope, || {
                let path = HSTRING::from(path.as_os_str());
                let name = HSTRING::from(name);
                let origin = HSTRING::from(origin);
                // SAFETY: this dedicated thread owns the COM apartment. All
                // input strings outlive the calls, and all interfaces are
                // released before CoUninitialize.
                unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
                    let result = (|| {
                        let attachment: IAttachmentExecute =
                            CoCreateInstance(&AttachmentServices, None, CLSCTX_INPROC_SERVER)?;
                        attachment.SetClientGuid(&GUID::from_u128(
                            0x68341e44_580b_43f7_8213_6732d90f8dbc,
                        ))?;
                        attachment.SetSource(&origin)?;
                        attachment.SetFileName(&name)?;
                        attachment.SetLocalPath(&path)?;
                        attachment.Save()
                    })();
                    CoUninitialize();
                    result
                }
            })?
            .join()
            .map_err(|_| SaveError::Attachment)?
            .map_err(|error| {
                #[cfg(test)]
                eprintln!("Windows Attachment Services failed with {:?}", error.code());
                let _ = error;
                SaveError::Attachment
            })
    })
}
