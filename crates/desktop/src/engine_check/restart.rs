//! Both processes must run the same loopback origin. The worker may
//! populate *new* stores but never selects which stores the parent erases.
use mellow_model::Id;
use std::{
    env, io,
    net::{Ipv4Addr, TcpListener},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const WORKER: &str = "MELLOW_WEBKIT_TEST_WORKER";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Check {
    nonce: Id,
    pub port: u16,
}

impl Check {
    pub fn fresh() -> io::Result<Self> {
        // Release the ephemeral port before the worker starts. Both
        // processes have to bind it themselves before making any request.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        Ok(Self {
            nonce: Id::new_v4(),
            port: listener.local_addr()?.port(),
        })
    }

    pub fn worker() -> Result<Option<Self>, &'static str> {
        env::var_os(WORKER)
            .map(|s| {
                s.to_str()
                    .and_then(Self::parse)
                    .ok_or("Invalid test settings.")
            })
            .transpose()
    }

    fn parse(value: &str) -> Option<Self> {
        let (key, address) = value.split_once('/')?;
        let nonce = key.parse::<Id>().ok()?;
        let port = address.parse().ok()?;
        (nonce.get_version_num() == 4 && port >= 1024).then_some(Self { nonce, port })
    }

    pub fn names(self) -> [Id; 3] {
        // A private UUIDv8 namespace, disjoint from all v4 Space IDs.
        // Never interpret an argument as an actual data store identifier.
        std::array::from_fn(|i| {
            let mut bytes = *self.nonce.as_bytes();
            bytes[..4].copy_from_slice(&[b'M', b'N', b'T', i as u8]);
            bytes[6] = 0x80 | (bytes[6] & 15);
            bytes[8] = 0x80 | (bytes[8] & 63);
            Id::from_bytes(bytes)
        })
    }

    pub fn launch(
        self,
        mut command: Command,
        budget: Duration,
        mut pump: impl FnMut(),
    ) -> io::Result<()> {
        let mut child = command
            .env(WORKER, format!("{}/{}", self.nonce, self.port))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()?;
        let start = Instant::now();
        let failure = loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(_)) => return Err(io::Error::other("test process failed")),
                Err(error) => break error,
                Ok(None) if start.elapsed() >= budget => break io::ErrorKind::TimedOut.into(),
                Ok(None) => pump(),
            }
        };
        let _ = child.kill();
        let _ = child.wait();
        Err(failure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_probe::Probe;

    #[test]
    fn only_synthetic_stores_can_be_selected() {
        let check = Check::fresh().unwrap();
        for (i, id) in check.names().into_iter().enumerate() {
            assert_ne!(id, check.nonce);
            assert_eq!(id.get_version_num(), 8);
            assert_eq!(&id.as_bytes()[..4], &[b'M', b'N', b'T', i as u8]);
            assert!(Check::parse(&format!("{id}/8231")).is_none());
        }
        let other = Check::fresh().unwrap();
        assert_ne!(check.names(), other.names());
        assert_eq!(
            Check::parse(&format!("{}/{}", check.nonce, check.port)),
            Some(check)
        );
        for port in ["0", "443", "65536", "127.0.0.1:8000", "8231/path"] {
            assert!(Check::parse(&format!("{}/{port}", check.nonce)).is_none());
        }
    }

    #[tokio::test]
    async fn worker_releases_the_original_origin_before_reopen() {
        if let Some(check) = Check::worker().unwrap() {
            let server = Probe::start_at(check.port).await.unwrap();
            assert_eq!(server.port(), check.port);
            // Do not let an empty subprocess test filter give a false pass.
            std::fs::create_dir(check.names()[0].to_string()).unwrap();
            return;
        }
        let check = Check::fresh().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(check.names()[0].to_string());
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args(["--exact", std::thread::current().name().unwrap()])
            .current_dir(temp.path());
        check
            .launch(command, Duration::from_secs(30), || {
                std::thread::sleep(Duration::from_millis(20))
            })
            .unwrap();
        let server = Probe::start_at(check.port).await.unwrap();
        assert_eq!(server.port(), check.port);
        assert!(path.is_dir());
    }
}
