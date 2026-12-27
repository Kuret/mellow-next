use crate::{Key, Session};
use mellow_relay::Log;
use mellow_sync::{Binding, Profile};
use std::{
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, runtime::Builder};

pub(super) fn wait_for(what: &str, check: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(12);
    while !check() {
        assert!(Instant::now() < end, "Timed out waiting for {what}");
        thread::sleep(Duration::from_millis(8));
    }
}

pub(super) fn paired(
    dir: &Path,
) -> (
    tokio::runtime::Runtime,
    tokio::task::JoinHandle<()>,
    Arc<Session>,
    Arc<Session>,
) {
    let mut relay = Log::create(&dir.join("relay.sqlite")).unwrap();
    let stream = relay.add_stream().unwrap();
    let key = Key::generate();
    let service = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let listener = service.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let mut enroll = |name: &str| {
        let (device, token) = relay.enroll(stream).unwrap();
        let credential = Profile {
            endpoint: endpoint.clone(),
            token,
            binding: Binding { device, stream },
            key: key.encode(),
        };
        Session::import_profile(
            dir.join(name).to_str().unwrap().into(),
            serde_json::to_vec(&credential).unwrap(),
        )
        .unwrap()
    };
    let a = enroll("laptop");
    let b = enroll("phone");
    let task = service.spawn(async move {
        axum::serve(listener, mellow_relay::router(relay))
            .await
            .unwrap()
    });
    wait_for("the two peers", || {
        a.sidebar().connected && b.sidebar().connected
    });
    (service, task, a, b)
}
