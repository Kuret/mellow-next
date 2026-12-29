//! Keep the temporary home, display and runtime directory private. Only
//! give normal browser profiles their local session's sound endpoint.
use sha2::{Digest, Sha256};
use std::{
    env, fs, io,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
    process::Command,
    sync::Mutex,
};

fn address(runtime: &Path) -> Option<String> {
    let dir = fs::symlink_metadata(runtime).ok()?;
    let uid = rustix::process::getuid().as_raw();
    if !runtime.is_absolute() || !dir.is_dir() || dir.uid() != uid || dir.mode() & 0o077 != 0 {
        return None;
    }
    let pulse = runtime.join("pulse");
    let parent = fs::symlink_metadata(&pulse).ok()?;
    if !parent.is_dir() || parent.uid() != uid || parent.mode() & 0o022 != 0 {
        return None;
    }
    let socket = pulse.join("native");
    let metadata = fs::symlink_metadata(&socket).ok()?;
    let value = socket.to_str()?;
    // libpulse parses whitespace as a list of alternate endpoints.
    if !metadata.file_type().is_socket()
        || metadata.uid() != uid
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Some(format!("unix:{value}"))
}

// An artifact Firefox build can send document.title on every rename, even
// after the application overrides the initial stream properties. The Linux
// audio build pins both operations. Match the stamp to the installed library
// so a partial upgrade or a copied older renderer can't inherit this route.
// Authentication of the package belongs to the signed update channel.
#[derive(PartialEq)]
struct Library {
    stamp: String,
    device: u64,
    inode: u64,
    length: u64,
    changed: (i64, i64),
}

fn gecko_ready(binary: &Path) -> bool {
    static VALID: Mutex<Option<Library>> = Mutex::new(None);
    let Some(dir) = binary.parent() else {
        return false;
    };
    let marker = dir.join("mellow-audio.sha256");
    let Ok(meta) = marker.symlink_metadata() else {
        return false;
    };
    if !meta.is_file() || meta.len() != 65 {
        return false;
    }
    let Ok(stamp) = fs::read_to_string(marker) else {
        return false;
    };
    let path = dir.join("libxul.so");
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 || meta.len() > 1 << 30 {
        return false;
    }
    let key = Library {
        stamp,
        device: meta.dev(),
        inode: meta.ino(),
        length: meta.len(),
        changed: (meta.ctime(), meta.ctime_nsec()),
    };
    if VALID.lock().unwrap().as_ref() == Some(&key) {
        return true;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut sha = Sha256::new();
    if io::copy(&mut file, &mut sha).ok() != Some(key.length)
        || format!("{:x}\n", sha.finalize()) != key.stamp
    {
        return false;
    }
    *VALID.lock().unwrap() = Some(key);
    true
}

fn attach(command: &mut Command, runtime: &Path, gecko: bool) {
    if let Some(server) = address(runtime)
        && (!gecko || gecko_ready(Path::new(command.get_program())))
    {
        command.env("PULSE_SERVER", server).env(
            "PULSE_PROP_OVERRIDE",
            r#"application.name="Mellow Next" media.name="Mellow Next audio""#,
        );
    }
}

pub(super) fn configure(command: &mut Command, gecko: bool) {
    if let Some(dir) = env::var_os("XDG_RUNTIME_DIR") {
        attach(command, Path::new(&dir), gecko);
    }
}

#[cfg(all(feature = "audio-tests", feature = "ladybird-profiles"))]
pub(super) fn private_lab() -> bool {
    env::var("MELLOW_NULL_SINK").as_deref() == Ok("check")
        && env::var("XDG_RUNTIME_DIR").as_deref() == Ok("/run/sound")
        && !Path::new("/dev/snd").exists()
        && address(Path::new("/run/sound")).as_deref() == Some("unix:/run/sound/pulse/native")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixListener,
    };

    fn session(path: &Path) -> UnixListener {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(path.join("pulse")).unwrap();
        fs::set_permissions(path.join("pulse"), fs::Permissions::from_mode(0o700)).unwrap();
        UnixListener::bind(path.join("pulse/native")).unwrap()
    }

    #[test]
    fn only_a_private_local_socket_can_reach_a_profile() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let path = root.join("pulse/native");
        assert_eq!(address(root), None);
        let socket = session(root);
        assert_eq!(address(root).unwrap(), format!("unix:{}", path.display()));
        let mut cmd = super::super::isolated(Path::new("/engine"), Path::new("/temporary"));
        assert!(!cmd.get_envs().any(|(key, _)| key == "PULSE_SERVER"));
        attach(&mut cmd, root, false);
        assert!(
            cmd.get_envs()
                .any(|(key, val)| key == "PULSE_SERVER" && val.is_some())
        );
        assert!(
            cmd.get_envs()
                .any(|(key, val)| key == "XDG_RUNTIME_DIR" && val == Some("/temporary".as_ref()))
        );
        fs::set_permissions(root, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(address(root), None);
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
        let other = root.join("server");
        fs::rename(&path, &other).unwrap();
        symlink(other, &path).unwrap();
        assert_eq!(address(root), None);
        drop(socket);
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"file").unwrap();
        assert_eq!(address(root), None);
        let unsafe_dir = root.join("server tcp:localhost");
        fs::create_dir(&unsafe_dir).unwrap();
        let _socket = session(&unsafe_dir);
        assert_eq!(address(&unsafe_dir), None);
    }

    #[test]
    fn a_stale_or_missing_gecko_marker_never_grants_audio() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let _socket = session(root);
        let active = || {
            let mut cmd = super::super::isolated(&root.join("firefox"), Path::new("/temporary"));
            attach(&mut cmd, root, true);
            cmd.get_envs()
                .any(|(key, val)| key == "PULSE_SERVER" && val.is_some())
        };
        let library = root.join("libxul.so");
        let stamp = root.join("mellow-audio.sha256");
        fs::write(&library, b"new").unwrap();
        assert!(!active());
        fs::write(&stamp, format!("{:x}\n", Sha256::digest(b"new"))).unwrap();
        assert!(active());
        assert!(active());
        fs::write(&library, b"old").unwrap();
        assert!(!active());
        fs::write(&library, b"new").unwrap();
        assert!(active());
        fs::remove_file(&stamp).unwrap();
        assert!(!active());
    }
}
