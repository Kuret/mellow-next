//! Supplement focus loss and the session watchdog with compositor-independent
//! sleep and screen-lock notifications. This never acquires an inhibitor.
use super::{Arc, Browser, Cx, Session};
use futures_util::StreamExt;
use gpui::{BackgroundExecutor, Task};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use zbus::{
    Connection, Proxy,
    fdo::PropertiesProxy,
    proxy::CacheProperties,
    zvariant::{OwnedObjectPath, Value},
};

const LOGIN: &str = "org.freedesktop.login1";
const SESSION: &str = "org.freedesktop.login1.Session";

pub(in super::super) struct Watch {
    pending: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Watch {
    pub(in super::super) fn start(root: &Arc<Session>, executor: &BackgroundExecutor) -> Self {
        let pending = Arc::new(AtomicBool::new(false));
        let flag = pending.clone();
        let root = Arc::downgrade(root);
        let timer = executor.clone();
        let task = executor.spawn(async move {
            let lock = || {
                // Invalidate pending password checks and grants even when
                // the compositor has stopped asking for frames.
                flag.store(true, Ordering::Release);
                if let Some(main) = root.upgrade() {
                    let _ = main.lock_protected_spaces();
                }
            };
            let mut retry = 1;
            loop {
                // A system bus is optional, e.g. inside a container. Failure
                // to connect must not periodically discard a user's work.
                if let Ok(bus) = Connection::system().await
                    && watch(&bus, &lock).await.is_ok()
                {
                    retry = 1;
                }
                timer.timer(Duration::from_secs(retry)).await;
                retry = (retry * 2).min(60);
            }
        });
        Self {
            pending,
            _task: task,
        }
    }
}

impl Browser {
    pub(in super::super) fn check_linux_lock(&mut self, cx: &mut Cx) {
        if self.login.pending.swap(false, Ordering::AcqRel) {
            self.release_gate(cx);
            self.expire_partitions(true, cx);
            cx.notify();
        }
    }
}

async fn watch(bus: &Connection, lock: &impl Fn()) -> zbus::Result<()> {
    let manager = Proxy::new(
        bus,
        LOGIN,
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await?;
    let mut owners = manager.receive_owner_changed().await?;
    let mut sleep = manager.receive_signal("PrepareForSleep").await?;
    let session = watch_session(&manager, lock);
    tokio::pin!(session);
    let mut have_session = true;
    loop {
        tokio::select! {
            // Cover both edges. A quick resume may be the first message
            // received by a process that was already frozen.
            message = sleep.next() => {
                if message.is_none() { break; }
                lock();
            }
            _ = owners.next() => break,
            result = &mut session, if have_session => {
                // Some services have no associated display session.
                // Keep the system-wide sleep subscription in that case.
                if result.is_ok() { break; }
                have_session = false;
            }
        }
    }
    // A restarted logind can give the same session a new object path.
    lock();
    Ok(())
}

async fn watch_session(manager: &Proxy<'_>, lock: &impl Fn()) -> zbus::Result<()> {
    // PID 0 means the D-Bus caller. A user service may only have a display
    // session. Signals are emitted on the real path, never on /self or /auto.
    let path: OwnedObjectPath = match manager.call("GetSessionByPID", &0u32).await {
        Ok(path) => path,
        Err(_) => manager.call("GetSession", &"auto").await?,
    };
    let session = Proxy::new(manager.connection(), LOGIN, &path, SESSION).await?;
    let mut requests = session.receive_signal("Lock").await?;
    let properties = PropertiesProxy::builder(manager.connection())
        .destination(LOGIN)?
        .path(&path)?
        .cache_properties(CacheProperties::No)
        .build()
        .await?;
    let mut changes = properties
        .receive_properties_changed_with_args(&[(0, SESSION)])
        .await?;
    loop {
        tokio::select! {
            request = requests.next() => {
                if request.is_none() { break; }
                lock();
            }
            change = changes.next() => {
                let Some(change) = change else { break };
                let Ok(args) = change.args() else {
                    lock();
                    continue;
                };
                let props = args.changed_properties();
                if props.get("Active") == Some(&Value::Bool(false))
                    || props.get("LockedHint") == Some(&Value::Bool(true))
                    || args.invalidated_properties().iter().any(|key| matches!(*key, "Active" | "LockedHint"))
                {
                    lock();
                }
            }
        }
    }
    Ok(())
}
