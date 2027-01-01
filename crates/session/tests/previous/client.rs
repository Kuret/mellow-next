//! Runs inside an earlier build. `build.sh` copies it there as an example,
//! so it may only use what that build already had.
use mellow_model::{Command, Id};
use mellow_session::Session;
use mellow_sync::{Client, link::Joining};
use std::{io::BufRead, path::Path};

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args[0].as_str() {
        "open" => open(&args[1..]),
        "sync" => sync(Path::new(&args[1]), Path::new(&args[2])),
        other => panic!("Unknown command {other}"),
    }
}

/// open DIR [SPACE PASSWORD]
fn open(args: &[String]) {
    let session = match Session::from_path(Path::new(&args[0]), None) {
        Ok(session) => session,
        Err(error) => return println!("refused {error:#}"),
    };
    if let [_, space, password] = args {
        let ticket = session.begin_protected().unwrap();
        match session.open_protected(ticket, space.clone(), password.clone()) {
            Ok(_) => println!("opened Space"),
            Err(error) => println!("refused Space {error:#}"),
        };
    } else {
        println!("opened");
    }
}

/// sync DATABASE JOINING. One line per state. `edit` on stdin adds a Space.
fn sync(db: &Path, joining: &Path) {
    let joining: Joining = serde_json::from_slice(&std::fs::read(joining).unwrap()).unwrap();
    let profile = joining.finish().unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let client = Client::start_borrowed(db, &profile, false).unwrap();
    client
        .enable_personal(&profile, Some(joining.history().unwrap()))
        .unwrap();
    client.set_online(true);
    let mut changes = client.subscribe();
    runtime.spawn(async move {
        loop {
            let s = changes.borrow_and_update().clone();
            println!("{:?} {} {}", s.connection, s.applied, s.pending);
            if changes.changed().await.is_err() {
                return;
            }
        }
    });
    for line in std::io::stdin().lock().lines() {
        if line.unwrap() == "edit" {
            let (id, name) = (Id::new_v4(), "From the older build".into());
            client.edit(Command::CreateSpace { id, name }).unwrap();
        }
    }
}
