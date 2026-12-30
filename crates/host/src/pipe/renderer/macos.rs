//! Inspect only the sandbox of the renderer identified by the local wheel test.
//! A sandbox on the parent could be inherited, so it isn't evidence of an
//! additional policy on the page process.
use mellow_sites::Engine;
use std::path::PathBuf;

#[derive(Clone, PartialEq, Eq)]
struct Identity {
    parent: u32,
    start: (u64, u64),
    executable: PathBuf,
}

fn sample(
    helper: u32,
    engine: Engine,
    renderer: u32,
    mut identity: impl FnMut(u32) -> Option<Identity>,
    mut sandboxed: impl FnMut(u32) -> Option<bool>,
) -> Option<(bool, bool)> {
    if renderer == 0 || renderer == helper {
        return None;
    }
    let broker = identity(helper)?;
    let dir = broker.executable.parent()?;
    let expected = match engine {
        Engine::Chromium if broker.executable.ends_with("Contents/MacOS/mellowcef") =>
            dir.parent()?.join("Frameworks/mellowcef Helper (Renderer).app/Contents/MacOS/mellowcef Helper (Renderer)"),
        Engine::Gecko if broker.executable.ends_with("Contents/MacOS/firefox") =>
            dir.join("plugin-container.app/Contents/MacOS/plugin-container"),
        _ => return None,
    };
    let page = identity(renderer)?;
    if page.parent != helper || page.executable != expected {
        return None;
    }
    let flags = (sandboxed(renderer)?, sandboxed(helper)?);
    // A renderer or helper could exit between observations. Never credit
    // evidence from a different process which was assigned the same number.
    (identity(renderer)? == page && identity(helper)? == broker).then_some(flags)
}

#[cfg(target_os = "macos")]
mod kernel {
    use super::super::RendererStatus;
    use super::{Engine, Identity, sample};
    use libc::{c_char, c_int, pid_t};
    use std::{
        ffi::{CStr, OsStr},
        mem::{self, MaybeUninit},
        os::unix::ffi::OsStrExt,
        ptr,
    };

    fn identity(id: u32) -> Option<Identity> {
        let pid = pid_t::try_from(id).ok()?;
        let mut info = MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = size_of::<libc::proc_bsdinfo>() as c_int;
        // SAFETY: libproc receives a writable buffer for this exact flavor.
        // Consume it only if the kernel returned the full structure.
        let bytes = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if bytes != size {
            return None;
        }
        // SAFETY: complete, initialized integer fields, including the process
        // birth time. geteuid takes no arguments.
        let info = unsafe { info.assume_init() };
        if info.pbi_pid != id || info.pbi_uid != unsafe { libc::geteuid() } {
            return None;
        }
        let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: the length is the full capacity of this fixed output buffer.
        if unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) } <= 0 {
            return None;
        }
        let name = CStr::from_bytes_until_nul(&path).ok()?.to_bytes();
        Some(Identity {
            parent: info.pbi_ppid,
            start: (info.pbi_start_tvsec, info.pbi_start_tvusec),
            executable: OsStr::from_bytes(name).into(),
        })
    }

    pub(in super::super) fn observe(
        helper: u32,
        engine: Engine,
        renderer: u32,
    ) -> Option<RendererStatus> {
        let parent = pid_t::try_from(helper).ok()?;
        let target = pid_t::try_from(renderer).ok()?;
        if parent <= 1 || target <= 1 || parent == target {
            return None;
        }
        // A helper reply alone is never permission to query another process.
        let mut children = [0 as pid_t; 256];
        // SAFETY: the buffer and byte count describe this array of pid_t.
        let count = unsafe {
            libc::proc_listchildpids(
                parent,
                children.as_mut_ptr().cast(),
                size_of_val(&children) as c_int,
            )
        };
        if count <= 0 || !children.contains(&target) {
            return None;
        }

        // Chromium uses sandbox_check(pid, NULL, 0) to query Seatbelt. This
        // diagnostic must still allow startup on systems without the symbol.
        type Check = unsafe extern "C" fn(pid_t, *const c_char, c_int, ...) -> c_int;
        // SAFETY: the name is a static C string and RTLD_DEFAULT searches the
        // process's loaded images. No path from the engine is opened.
        let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"sandbox_check".as_ptr()) };
        if symbol.is_null() {
            return None;
        }
        // SAFETY: this is the system function's C ABI, including varargs.
        let check = unsafe { mem::transmute::<*mut libc::c_void, Check>(symbol) };
        let (page_sandboxed, helper_sandboxed) =
            sample(helper, engine, renderer, identity, |pid| {
                // SAFETY: positive, checked pid. No operation or filters means
                // this call takes no trailing parameters.
                match unsafe { check(pid as pid_t, ptr::null(), 0) } {
                    0 => Some(false),
                    1 => Some(true),
                    _ => None,
                }
            })?;
        Some(RendererStatus::Mac {
            page_sandboxed,
            helper_sandboxed,
        })
    }
}

#[cfg(target_os = "macos")]
pub(super) use kernel::observe;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn chrome() -> (Identity, Identity) {
        let path = "/Test Browser.app/Contents/Helpers/mellowcef.app/Contents";
        (
            Identity { parent: 11, start: (20, 1), executable: format!("{path}/MacOS/mellowcef").into() },
            Identity { parent: 22, start: (20, 2), executable: format!("{path}/Frameworks/mellowcef Helper (Renderer).app/Contents/MacOS/mellowcef Helper (Renderer)").into() },
        )
    }

    #[test]
    fn only_query_the_correct_mac_renderer_in_the_brokers_bundle() {
        let (mut helper, mut page) = chrome();
        let run = |engine, helper: &Identity, page: &Identity| {
            sample(
                22,
                engine,
                33,
                |pid| Some(if pid == 22 { helper } else { page }.clone()),
                |pid| Some(pid == 33),
            )
        };
        assert_eq!(run(Engine::Chromium, &helper, &page), Some((true, false)));
        assert_eq!(run(Engine::Gecko, &helper, &page), None);
        helper.executable = "/Mellow Gecko.app/Contents/MacOS/firefox".into();
        page.executable =
            "/Mellow Gecko.app/Contents/MacOS/plugin-container.app/Contents/MacOS/plugin-container"
                .into();
        assert_eq!(run(Engine::Gecko, &helper, &page), Some((true, false)));
        assert_eq!(run(Engine::WebKit, &helper, &page), None);
        assert_eq!(run(Engine::Chromium, &helper, &page), None);
        page.parent = 11;
        assert_eq!(
            sample(
                22,
                Engine::Gecko,
                33,
                |pid| Some(if pid == 22 { &helper } else { &page }.clone()),
                |_| panic!()
            ),
            None
        );
        page.parent = 22;
        page.executable =
            "/Other.app/Contents/MacOS/plugin-container.app/Contents/MacOS/plugin-container".into();
        assert_eq!(run(Engine::Gecko, &helper, &page), None);
    }

    #[test]
    fn reject_missing_mac_evidence_or_a_replaced_process() {
        let (helper, page) = chrome();
        let read = |pid| Some(if pid == 22 { &helper } else { &page }.clone());
        assert_eq!(sample(22, Engine::Chromium, 22, read, |_| panic!()), None);
        for affected in [22, 33] {
            assert_eq!(
                sample(22, Engine::Chromium, 33, read, |pid| (pid != affected)
                    .then_some(true)),
                None
            );
            let seen = Cell::new(false);
            assert_eq!(
                sample(
                    22,
                    Engine::Chromium,
                    33,
                    |pid| {
                        let mut id = read(pid)?;
                        if pid == affected && seen.replace(true) {
                            id.start.1 += 1;
                        }
                        Some(id)
                    },
                    |pid| Some(pid == 33)
                ),
                None
            );
        }
    }
}
