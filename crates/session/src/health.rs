use crate::Session;
use mellow_sync::{Connection, Health, Interruption};
use mellow_wire::Stop;
use std::time::Duration;

#[uniffi::export]
impl Session {
    /// Requested only while the sync panel is open. Never put contact times
    /// into the sidebar change token or display them for a locked stream.
    pub fn sync_details(&self) -> String {
        let view = self.client.snapshot();
        if !self.paired || view.model.is_none() {
            return String::new();
        }
        let mut details = describe(view.connection, self.client.health());
        if !self.is_isolated() {
            if self.client.visits_paused() {
                details.push_str("\nHistory sync is paused.");
            } else if self.client.visits_pending().unwrap_or(true) {
                details.push_str("\nHistory changes are waiting to sync.");
            } else if view.connection == Connection::Connected && !self.client.visits_connected() {
                details.push_str("\nConnecting history sync…");
            }
        }
        details
    }
}

fn duration(span: Duration) -> String {
    let n = span.as_secs();
    let (value, unit) = match n {
        0..=59 => (n, "sec"),
        60..=3599 => (n / 60, "min"),
        3600..=86399 => (n / 3600, "hr"),
        _ => (n / 86400, "day"),
    };
    if value > 1 && unit == "day" {
        return format!("{value} days");
    }
    format!("{value} {unit}")
}

fn describe(connection: Connection, health: Health) -> String {
    let mut lines = Vec::new();
    if let Some(reason) = match connection {
        Connection::Paused(reason) => Some(match reason {
            Stop::Access => "The server denied access to this device.",
            Stop::WrongStream => "The server or sync profile has changed.",
            Stop::Rollback => "The server’s history no longer matches this device.",
            Stop::Unsupported => {
                "Another device uses a newer version. Update Mellow Next on this device to continue syncing."
            }
            Stop::Invalid => "Mellow Next couldn’t verify or save a change.",
            Stop::Expired => "The server is missing part of the sync history.",
            Stop::Rekey => "This device needs new sync keys.",
        }),
        Connection::Retrying | Connection::Connecting => {
            health.interruption.map(|problem| match problem {
                Interruption::SecureConnection => "Couldn’t establish a secure connection.",
                Interruption::Timeout => "The server didn’t respond in time.",
                Interruption::Interrupted => "Couldn’t reach the server.",
            })
        }
        _ => None,
    } {
        lines.push(reason.into());
    }
    let mut contact = match health.contact_age {
        None => "No server response this session".into(),
        Some(age) if age.as_secs() < 5 => "Server responded just now".into(),
        Some(age) => format!("Server responded {} ago", duration(age)),
    };
    if let Some(upload) = health.upload {
        let millis = upload.as_millis();
        let label = if millis == 0 {
            "<1".into()
        } else {
            millis.to_string()
        };
        contact.push_str(&format!(" · Last upload {label} ms"));
    }
    lines.push(contact);
    if let Some(elapsed) = health.busy_for.filter(|time| time.as_secs() >= 5) {
        lines.push(format!("Changes pending for {}", duration(elapsed)));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, peers};

    #[test]
    fn upload_latency_belongs_only_to_the_sending_device() {
        let dir = tempfile::tempdir().unwrap();
        let (_rt, _task, a, b) = peers::paired(dir.path());
        assert!(a.sync_details().contains("Server responded"));
        assert!(!b.sync_details().contains("upload"));
        let _ = a
            .perform(Action::NewTab, String::new(), "Work".into())
            .unwrap();
        peers::wait_for("the first receipt", || {
            a.sync_details().contains("Last upload")
        });
        peers::wait_for("the other device", || !b.sidebar().rows.is_empty());
        assert!(!b.sync_details().contains("upload"));
        a.set_online(false);
        peers::wait_for("offline", || a.sidebar().status == "Offline");
        assert!(a.sync_details().contains("Last upload"));
        b.lock().unwrap();
        assert!(b.sync_details().is_empty());
    }

    #[test]
    fn paused_stream_reports_why_without_an_endpoint_or_device_id() {
        let status = describe(
            Connection::Paused(Stop::WrongStream),
            Health {
                contact_age: Some(Duration::from_secs(60)),
                upload: Some(Duration::from_micros(4500)),
                busy_for: Some(Duration::from_secs(2 * 86400)),
                interruption: Some(Interruption::Interrupted),
            },
        );
        assert!(status.contains("sync profile"));
        assert!(status.contains("1 min ago"));
        assert!(status.contains("4 ms"));
        assert!(status.contains("pending for 2 days"));
        assert!(!status.contains("reach"));
        let fresh = describe(Connection::Connecting, Health::default());
        assert!(!fresh.contains("ago") && !fresh.contains("upload"));
    }
}
