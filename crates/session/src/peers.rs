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

fn linked<const N: usize>(
    dir: &Path,
    names: [&str; N],
    workers: usize,
) -> (
    tokio::runtime::Runtime,
    tokio::task::JoinHandle<()>,
    [Arc<Session>; N],
) {
    let mut relay = Log::create(&dir.join("relay.sqlite")).unwrap();
    let stream = relay.add_stream().unwrap();
    let key = Key::generate();
    let service = Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()
        .unwrap();
    let listener = service.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let peers = names.map(|name| {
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
    });
    let task = service.spawn(async move {
        axum::serve(listener, mellow_relay::router(relay))
            .await
            .unwrap()
    });
    wait_for("the peers", || {
        peers.iter().all(|peer| peer.sidebar().connected)
    });
    (service, task, peers)
}

pub(super) fn paired(
    dir: &Path,
) -> (
    tokio::runtime::Runtime,
    tokio::task::JoinHandle<()>,
    Arc<Session>,
    Arc<Session>,
) {
    let (service, task, [a, b]) = linked(dir, ["laptop", "phone"], 2);
    (service, task, a, b)
}

pub(super) fn five(
    dir: &Path,
) -> (
    tokio::runtime::Runtime,
    tokio::task::JoinHandle<()>,
    [Arc<Session>; 5],
) {
    linked(dir, ["fold", "linux", "macos", "windows", "ios"], 4)
}

#[cfg(test)]
mod five_tests;
#[cfg(test)]
mod spaces_tests;
