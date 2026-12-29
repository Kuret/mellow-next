//! Temporary, loopback-only enrollment for browser timings. Never accept
//! a server, credentials, or an account to invite from the caller.
use anyhow::{Context, Result, ensure};
use mellow_relay::{Log, serve_direct_until};
use mellow_sync::{
    Profile,
    link::{Inviting, Joining},
};
use mellow_wire::{
    direct::Identity,
    link::{LinkCode, Transport},
};
use rand::{Rng, rngs::OsRng};
use std::{net::SocketAddr, path::Path};
use tokio::net::TcpListener;

pub(super) async fn provision(
    directory: &Path,
    listener: &TcpListener,
    address: SocketAddr,
    count: usize,
) -> Result<Identity> {
    ensure!(
        matches!(count, 2 | 3 | 5 | 6)
            && listener.local_addr()?.ip().is_loopback()
            && address.ip().is_loopback(),
        "Use two or five local browsers with an optional offline device."
    );
    crate::new_directory(directory)?;
    let mut db = Log::create(&directory.join("relay.sqlite"))?;
    let (identity, setup) = {
        let seed = OsRng.r#gen();
        (Identity::from_seed(&seed)?, Identity::from_seed(&seed)?)
    };
    let endpoint = Transport::direct_endpoint(&address.to_string(), identity.fingerprint())
        .context("Invalid test relay address.")?;
    let code = db.first_device(&endpoint, false)?;
    // Drain setup connections before starting the traffic counters, but
    // keep the same listener bound through the handoff.
    let mut profiles = Vec::new();
    serve_direct_until(listener, db, setup, async {
        profiles = enroll(&code, count)
            .await
            .map_err(|reason| anyhow::anyhow!("Could not pair the test browsers ({reason:?})."))?;
        Ok(())
    })
    .await?;
    crate::write_profiles(directory, &profiles)?;
    Ok(identity)
}

async fn enroll(code: &LinkCode, count: usize) -> mellow_sync::link::Result<Vec<Profile>> {
    let mut owner = Joining::new(&code.encode())?;
    owner.advance().await?;
    owner.advance().await?;
    let mut profiles = vec![owner.finish()?];
    while profiles.len() < count {
        let first = &profiles[0];
        let mut invite = Inviting::new(first)?;
        invite.advance(first).await?;
        let mut join = Joining::new(invite.share().ok_or(mellow_sync::link::Error::Changed)?)?;
        join.advance().await?;
        invite.advance(first).await?;
        invite
            .approve(
                first,
                join.digits().ok_or(mellow_sync::link::Error::Changed)?,
            )
            .await?;
        join.advance().await?;
        join.advance().await?;
        invite.advance(first).await?;
        profiles.push(join.finish()?);
    }
    Ok(profiles)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        demo::{prepare, serve},
        traffic::Traffic,
    };
    use mellow_model::{Command, HOME, Id, Placement};
    use mellow_sync::Client;
    use std::{collections::HashSet, time::Duration};

    #[tokio::test]
    async fn pair_five_browsers_and_an_offline_writer_over_direct_tls() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path().join("profiles");
        let relay = prepare(&root, 6, None, true).await?;
        let stats = Traffic::default();
        assert_eq!(stats.connections(), 0);
        let fingerprint = relay.identity.as_ref().unwrap().fingerprint();
        let server = tokio::spawn(serve(relay, Some(stats.clone())));
        let mut clients = Vec::new();
        let mut devices = HashSet::new();
        for n in 1..=6 {
            let profile: Profile = serde_json::from_slice(&std::fs::read(
                root.join(format!("peer-{n}.mellow.json")),
            )?)?;
            assert!(Transport::parse(&profile.endpoint) == Some(Transport::Direct(fingerprint)));
            assert!(devices.insert(profile.binding.device));
            clients.push(Client::start_with_network(
                &root.join(format!("test-{n}.sqlite")),
                profile,
                n != 6,
            )?);
        }
        let author = clients.last().unwrap();
        author.edit(Command::Open {
            id: Id::new_v4(),
            at: Placement::end(HOME),
            title: "Test page".into(),
            url: "https://example.test/".into(),
        })?;
        assert_eq!(author.snapshot().pending, 1);
        author.set_online(true);
        tokio::time::timeout(Duration::from_secs(8), async {
            for client in &clients {
                let mut status = client.subscribe();
                let state = status
                    .wait_for(|s| s.applied == 1 && s.pending == 0)
                    .await
                    .unwrap();
                assert!(state.model.is_some() && state.model == author.snapshot().model);
            }
        })
        .await?;
        assert_eq!(stats.connections(), clients.len() as u64);
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn reject_an_external_destination_before_creating_an_account() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path().join("profiles");
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        assert!(
            provision(&root, &listener, "192.0.2.1:443".parse()?, 2)
                .await
                .is_err()
        );
        assert!(!root.exists());
        Ok(())
    }
}
