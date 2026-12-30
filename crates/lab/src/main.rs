mod bench;
mod demo;
mod faults;
mod network;
mod traffic;
#[cfg(target_os = "linux")]
mod trial;
use anyhow::{Result, bail, ensure};
use mellow_relay::Log;
use mellow_sync::{Binding, Key, Profile, validate_endpoint};
use std::{
    env,
    fs::{DirBuilder, OpenOptions},
    path::Path,
};

fn profiles(log: &mut Log, endpoint: &str, count: usize) -> Result<Vec<Profile>> {
    validate_endpoint(endpoint)?;
    let stream = log.add_stream()?;
    let key = Key::generate();
    (0..count)
        .map(|_| {
            let (device, token) = log.enroll(stream)?;
            Ok(Profile {
                binding: Binding { device, stream },
                endpoint: endpoint.into(),
                token,
                key: key.encode(),
            })
        })
        .collect()
}

fn setup(dir: &Path, endpoint: &str, count: usize) -> Result<()> {
    ensure!(
        (2..=32).contains(&count),
        "Choose between 2 and 32 devices."
    );
    validate_endpoint(endpoint)?;
    new_directory(dir)?;
    let mut db = Log::create(&dir.join("relay.sqlite"))?;
    write_profiles(dir, &profiles(&mut db, endpoint, count)?)
}

fn new_directory(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        DirBuilder::new().mode(0o700).create(dir)?;
    }
    #[cfg(not(unix))]
    DirBuilder::new().create(dir)?;
    Ok(())
}

fn write_profiles(dir: &Path, profiles: &[Profile]) -> Result<()> {
    for (i, p) in profiles.iter().enumerate() {
        let path = dir.join(format!("peer-{}.mellow.json", i + 1));
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.write(true).create_new(true).open(path)?;
        serde_json::to_writer_pretty(&file, p)?;
        file.sync_all()?;
    }
    let count = profiles.len();
    println!("Created {count} private test profiles. Use a different file on each device.");
    Ok(())
}

#[tokio::main(worker_threads = 8)]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args == ["--version"] {
        println!("mellow-lab {}", mellow_version::LABEL);
        return Ok(());
    }
    match args.as_slice() {
        #[cfg(target_os = "linux")]
        [cmd, root] if cmd == "trial" => trial::run(Path::new(root)).await,
        [cmd, count] if cmd == "demo" => demo::run(count.parse()?).await,
        [cmd, dir, count, args @ ..] if matches!(cmd.as_str(), "local" | "resume-local") => {
            let (args, meter) = match args {
                [args @ .., flag] if flag == "--traffic" => {
                    (args, Some(traffic::Traffic::default()))
                }
                _ => (args, None),
            };
            let (args, direct_tls) = match args {
                [args @ .., flag] if flag == "--direct-tls" => (args, true),
                _ => (args, false),
            };
            ensure!(
                args.len() <= 1,
                "Use [RTT_MS] [--direct-tls] [--traffic] after the peer count."
            );
            let rtt = args.first().map(|arg| arg.parse()).transpose()?;
            if cmd == "local" {
                demo::local(Path::new(dir), count.parse()?, rtt, direct_tls, meter).await
            } else {
                demo::with_author(Path::new(dir), count.parse()?, rtt, direct_tls, meter).await
            }
        }
        [cmd, dir, endpoint, count] if cmd == "init" => {
            setup(Path::new(dir), endpoint, count.parse()?)
        }
        [cmd, count, tabs, trace] if cmd == "burst" => {
            bench::burst(count.parse()?, tabs.parse()?, Path::new(trace)).await
        }
        [cmd, count, actions, trace] if cmd == "bench" => {
            bench::run(count.parse()?, actions.parse()?, Path::new(trace), None).await
        }
        [cmd, count, actions, rtt, trace] if cmd == "network" => {
            bench::run(
                count.parse()?,
                actions.parse()?,
                Path::new(trace),
                Some(rtt.parse()?),
            )
            .await
        }
        [cmd, count, rounds, trace] if cmd == "resume" => {
            bench::resume(count.parse()?, rounds.parse()?, Path::new(trace)).await
        }
        [cmd, seed, actions] if cmd == "faults" => faults::run(seed.parse()?, actions.parse()?),
        _ => bail!(
            "Use mellow-lab demo PEERS, local DIRECTORY PEERS [RTT_MS] [--direct-tls] [--traffic], resume-local DIRECTORY PEERS [RTT_MS] [--direct-tls] [--traffic], init DIRECTORY ENDPOINT PEERS, {}bench PEERS ACTIONS TRACE.jsonl, burst PEERS TABS TRACE.jsonl, network PEERS ACTIONS RTT_MS TRACE.jsonl, resume PEERS TRIALS TRACE.jsonl or faults SEED ACTIONS.",
            if cfg!(target_os = "linux") {
                "trial DIRECTORY, "
            } else {
                ""
            }
        ),
    }
}
