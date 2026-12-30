//! Per-stream, in-memory observations. A heartbeat must not write a profile,
//! rebuild the sidebar, wake a locked Space or restart its idle timer.
use crate::{client::Client, transport::WAKE_REPLY};
use std::{
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};
use tokio_tungstenite::tungstenite::Error;

/// One 64 KiB checkpoint chunk takes about this long at 512 kbit/s. Any
/// longer silence in a replay or download may be a dead route.
pub(crate) const CATCH_UP: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Interruption {
    Timeout,
    SecureConnection,
    Interrupted,
}

fn tls_error<'a>(error: &'a (dyn std::error::Error + 'static)) -> Option<&'a rustls::Error> {
    error.downcast_ref().or_else(|| {
        error
            .downcast_ref::<std::io::Error>()?
            .get_ref()?
            .downcast_ref()
    })
}

/// The raw-public-key verifier reports a mismatched pin through this
/// specific rustls error. A dropped connection is still retryable.
pub(crate) fn pin_rejected(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            tls_error(cause),
            Some(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure
            ))
        )
    })
}

impl From<&anyhow::Error> for Interruption {
    fn from(error: &anyhow::Error) -> Self {
        // Never stringify an error. It may contain a request, a credential
        // or a response chosen by the other end.
        for cause in error.chain() {
            if cause.is::<tokio::time::error::Elapsed>()
                || cause
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::TimedOut)
            {
                return Self::Timeout;
            }
            if tls_error(cause).is_some()
                || matches!(cause.downcast_ref::<Error>(), Some(Error::Tls(_)))
            {
                return Self::SecureConnection;
            }
        }
        Self::Interrupted
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Health {
    /// Time since the last validated server response during this session.
    pub contact_age: Option<Duration>,
    /// From the start of sending one edit until its first valid receipt or echo.
    /// This does not measure paint on another device or time spent offline.
    pub upload: Option<Duration>,
    /// How long the queue has remained nonempty during this session.
    pub busy_for: Option<Duration>,
    pub interruption: Option<Interruption>,
}

impl Health {
    /// Called only on a wake or path notification. If a local edit has
    /// already spent a round trip waiting without any sign of life, it
    /// serves as our probe. A busy but advancing queue stays connected.
    pub(crate) fn stale_at_wake(self) -> bool {
        self.contact_age.is_some_and(|age| {
            age >= Duration::from_secs(5)
                || (age >= WAKE_REPLY && self.busy_for.is_some_and(|d| d >= WAKE_REPLY))
        })
    }
}

#[derive(Default)]
struct Observations {
    contact: Option<SystemTime>,
    upload: Option<Duration>,
    busy_since: Option<SystemTime>,
    interruption: Option<Interruption>,
    catch_up: Option<SystemTime>,
}

/// Signs of life from one socket that is still fetching what it missed.
/// They end with that socket, so the next handshake starts with none.
pub(crate) struct CatchUp<'a>(&'a Monitor);

impl CatchUp<'_> {
    pub fn advanced(&self) {
        self.0.caught_up_at(Some(SystemTime::now()));
    }
}

impl Drop for CatchUp<'_> {
    fn drop(&mut self) {
        self.0.caught_up_at(None);
    }
}

#[derive(Default)]
pub(crate) struct Monitor(Mutex<Observations>);

impl Monitor {
    pub fn new(queued: usize) -> Self {
        let monitor = Self::default();
        monitor.queued(queued);
        monitor
    }

    pub fn queued(&self, count: usize) {
        let mut data = self.0.lock().unwrap();
        if count == 0 {
            data.busy_since = None;
        } else {
            data.busy_since.get_or_insert_with(SystemTime::now);
        }
    }

    pub fn interrupted(&self, error: &anyhow::Error) -> Interruption {
        let cause = error.into();
        self.set_interruption(Some(cause));
        cause
    }

    pub fn set_interruption(&self, cause: Option<Interruption>) {
        self.0.lock().unwrap().interruption = cause;
    }

    pub fn response(&self, sent: Option<Instant>) {
        let mut data = self.0.lock().unwrap();
        data.contact = Some(SystemTime::now());
        data.interruption = None;
        if let Some(sent) = sent {
            data.upload = Some(sent.elapsed());
        }
    }

    pub fn catch_up(&self) -> CatchUp<'_> {
        CatchUp(self)
    }

    fn caught_up_at(&self, at: Option<SystemTime>) {
        // Also runs while unwinding. Never panic a second time there.
        if let Ok(mut data) = self.0.lock() {
            data.catch_up = at;
        }
    }

    /// Called only on a wake. Time spent suspended counts as silence,
    /// and a clock that was set back proves nothing about the route.
    pub fn catching_up(&self, now: SystemTime) -> bool {
        let last = self.0.lock().unwrap().catch_up;
        last.is_some_and(|at| now.duration_since(at).is_ok_and(|age| age < CATCH_UP))
    }

    fn sample(&self, now: SystemTime) -> Health {
        let data = self.0.lock().unwrap();
        let age = |then| now.duration_since(then).ok();
        Health {
            contact_age: data.contact.and_then(age),
            upload: data.upload,
            busy_for: data.busy_since.and_then(age),
            interruption: data.interruption,
        }
    }
}

impl Client {
    pub fn health(&self) -> Health {
        self.shared.monitor.sample(SystemTime::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error as Io, ErrorKind};
    #[test]
    fn only_a_silent_queue_or_a_missed_heartbeat_can_skip_the_wake_probe() {
        let recent = Duration::from_millis(50);
        let older = Duration::from_secs(2);
        let check = |age, busy| {
            Health {
                contact_age: age,
                busy_for: busy,
                ..Health::default()
            }
            .stale_at_wake()
        };
        assert!(!check(None, Some(older)));
        assert!(!check(Some(recent), Some(older)));
        assert!(!check(Some(older), Some(recent)));
        assert!(!check(Some(older), None));
        assert!(check(Some(older), Some(older)));
        assert!(check(Some(Duration::from_secs(6)), None));
    }

    #[test]
    fn catch_up_evidence_expires_and_ends_with_its_socket() {
        let data = Monitor::default();
        let now = SystemTime::now();
        let socket = data.catch_up();
        assert!(!data.catching_up(now));
        socket.advanced();
        assert!(data.catching_up(SystemTime::now()));
        assert!(!data.catching_up(SystemTime::now() + CATCH_UP));
        assert!(!data.catching_up(SystemTime::UNIX_EPOCH));
        drop(socket);
        assert!(!data.catching_up(SystemTime::now()));
    }

    #[test]
    fn response_times_are_session_local_and_survive_idle_heartbeats() {
        let data = Monitor::new(1);
        let sample = || data.sample(SystemTime::now());
        assert!(sample().busy_for.is_some() && sample().contact_age.is_none());
        let started = Instant::now();
        data.response(Some(started));
        let upload = sample().upload.unwrap();
        data.queued(83);
        data.response(None);
        assert!(sample().contact_age.is_some() && sample().busy_for.is_some());
        assert_eq!(upload, sample().upload.unwrap());
        data.queued(0);
        assert!(sample().busy_for.is_none());
        assert!(data.sample(SystemTime::UNIX_EPOCH).contact_age.is_none());
        assert!(
            Monitor::default()
                .sample(SystemTime::now())
                .upload
                .is_none()
        );
    }

    #[test]
    fn reconnect_status_never_carries_remote_diagnostics() {
        let data = Monitor::default();
        let status = || data.sample(SystemTime::now()).interruption;
        let io = Io::new(
            ErrorKind::InvalidData,
            rustls::Error::General("private".into()),
        );
        data.interrupted(&Error::Io(io).into());
        assert_eq!(status(), Some(Interruption::SecureConnection));
        data.interrupted(&Io::new(ErrorKind::TimedOut, "private").into());
        assert_eq!(status(), Some(Interruption::Timeout));
        data.interrupted(&anyhow::anyhow!("private"));
        assert_eq!(status(), Some(Interruption::Interrupted));
        data.response(None);
        assert_eq!(status(), None);
    }
}
