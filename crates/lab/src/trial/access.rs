//! Tailscale Serve is the only proxy. The listening Unix socket is in a
//! private directory. Never expose this header-based authorization over TCP.
use anyhow::{Context, Result, ensure};
use axum::http::HeaderMap;
use serde_json::Value;
use std::{net::IpAddr, time::Duration};
use tokio::{process::Command, time::timeout};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Platform {
    Windows,
    Android,
}

impl Platform {
    pub fn name(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Android => "android",
        }
    }
}

#[derive(Clone)]
pub(super) struct Peer {
    pub platform: Platform,
    pub node: String,
}

pub(super) struct Owner {
    pub login: String,
    pub host: String,
    pub id: u64,
}

pub(super) async fn status() -> Result<Value> {
    let output = timeout(
        Duration::from_secs(4),
        Command::new("tailscale")
            .args(["status", "--json"])
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    ensure!(output.status.success(), "Cannot read Tailscale status.");
    Ok(serde_json::from_slice(&output.stdout)?)
}

pub(super) fn one<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    let mut values = headers.get_all(key).iter();
    let value = values.next()?.to_str().ok()?;
    (values.next().is_none() && !value.is_empty()).then_some(value)
}

impl Owner {
    pub fn from_status(snapshot: &Value, endpoint: &str) -> Result<Self> {
        let local = &snapshot["Self"];
        let id = local["UserID"]
            .as_u64()
            .context("Missing tailnet account.")?;
        let login = snapshot["User"][id.to_string()]["LoginName"]
            .as_str()
            .context("Missing Tailscale login.")?;
        let dns = local["DNSName"]
            .as_str()
            .context("Missing Tailscale name.")?
            .trim_end_matches('.');
        let url = url::Url::parse(endpoint)?;
        ensure!(
            !login.is_empty()
                && !dns.is_empty()
                && url.scheme() == "wss"
                && url.host_str() == Some(dns),
            "Use this machine’s Tailscale HTTPS name."
        );
        let host = url[url::Position::BeforeHost..url::Position::AfterPort].to_owned();
        Ok(Self {
            login: login.into(),
            host,
            id,
        })
    }

    pub fn authorize(&self, headers: &HeaderMap) -> Option<IpAddr> {
        if one(headers, "tailscale-user-login")? != self.login
            || one(headers, "x-forwarded-host")? != self.host
            || one(headers, "x-forwarded-proto")? != "https"
        {
            return None;
        }
        // Reject multiple addresses rather than choosing an untrusted element.
        one(headers, "x-forwarded-for")?.parse().ok()
    }

    pub fn peer(&self, snapshot: &Value, ip: IpAddr) -> Option<Peer> {
        let matched = snapshot["Peer"].as_object()?.values().find(|peer| {
            peer["UserID"].as_u64() == Some(self.id)
                && peer["TailscaleIPs"].as_array().is_some_and(|ips| {
                    ips.iter()
                        .any(|addr| addr.as_str().and_then(|s| s.parse().ok()) == Some(ip))
                })
        })?;
        let platform = match matched["OS"].as_str()? {
            "windows" => Platform::Windows,
            "android" => Platform::Android,
            _ => return None,
        };
        let node = matched["ID"].as_str()?.to_owned();
        (!node.is_empty()).then_some(Peer { node, platform })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_single_matching_serve_identity_can_see_the_downloads() {
        let data = json!({
            "Self":{"UserID":123,"DNSName":"desk.ts.net."},
            "User":{"123":{"LoginName":"rick@example.test"}},
            "Peer":{
                "pc":{"ID":"pc","UserID":123,"OS":"windows","TailscaleIPs":["100.100.1.1"]},
                "fold":{"ID":"fold","UserID":123,"OS":"android","TailscaleIPs":["100.100.1.2"]},
                "other":{"ID":"other","UserID":456,"OS":"windows","TailscaleIPs":["100.100.1.3"]}
            }
        });
        let owner = Owner::from_status(&data, "wss://desk.ts.net:9443/v1/live").unwrap();
        assert!(Owner::from_status(&data, "wss://elsewhere.ts.net:9443/v1/live").is_err());
        let mut h = HeaderMap::new();
        assert!(owner.authorize(&h).is_none());
        for (k, v) in [
            ("tailscale-user-login", "rick@example.test"),
            ("x-forwarded-host", "desk.ts.net:9443"),
            ("x-forwarded-proto", "https"),
            ("x-forwarded-for", "100.100.1.1"),
        ] {
            h.insert(k, v.parse().unwrap());
        }
        let peer = owner.peer(&data, owner.authorize(&h).unwrap()).unwrap();
        assert_eq!(peer.platform, Platform::Windows);
        assert!(owner.peer(&data, "100.100.1.3".parse().unwrap()).is_none());
        assert_eq!(
            owner
                .peer(&data, "100.100.1.2".parse().unwrap())
                .unwrap()
                .platform,
            Platform::Android
        );
        for (k, v) in [
            ("x-forwarded-host", "other.ts.net:9443"),
            ("x-forwarded-proto", "http"),
            ("tailscale-user-login", "nobody@example.test"),
            ("x-forwarded-for", "100.100.1.1, 100.100.1.2"),
        ] {
            let mut changed = h.clone();
            changed.insert(k, v.parse().unwrap());
            assert!(owner.authorize(&changed).is_none());
        }
        h.append("tailscale-user-login", "rick@example.test".parse().unwrap());
        assert!(owner.authorize(&h).is_none());
    }
}
