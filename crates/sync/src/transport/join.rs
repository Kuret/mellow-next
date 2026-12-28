//! Explicit enrollment for a build made for one disposable tailnet trial.
//! The binary contains the relay address and a public stream identifier only.
use super::{IO, Profile, connect, validate_endpoint};
use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use mellow_wire::Id;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use url::Url;
use zeroize::Zeroizing;

fn target(trial: &str) -> Result<(&str, Id)> {
    let (endpoint, scope) = trial.split_once('#').context("Missing test ID.")?;
    validate_endpoint(endpoint)?;
    let scope: Id = scope.parse()?;
    ensure!(
        endpoint.starts_with("wss://")
            && !scope.is_nil()
            && matches!(
                mellow_wire::link::Transport::parse(endpoint),
                Some(mellow_wire::link::Transport::Proxy)
            ),
        "Invalid test address."
    );
    Ok((endpoint, scope))
}

fn verify(mut data: Zeroizing<Vec<u8>>, endpoint: &str, scope: Id) -> Result<Vec<u8>> {
    ensure!(data.len() < 16 * 1024, "Invalid profile size.");
    let profile: Profile = serde_json::from_slice(&data)?;
    ensure!(
        profile.endpoint == endpoint && profile.binding.stream.scope == scope,
        "This profile belongs to a different test."
    );
    Ok(std::mem::take(&mut *data))
}

pub async fn join_trial(trial: &str, installation: Id) -> Result<Vec<u8>> {
    let (endpoint, scope) = target(trial)?;
    ensure!(!installation.is_nil(), "Missing installation ID.");
    let mut address = Url::parse(endpoint)?;
    address.set_path("/v1/join");
    let mut request = address.as_str().into_client_request()?;
    let headers = request.headers_mut();
    headers.insert("x-mellow-test", scope.to_string().parse()?);
    headers.insert("x-mellow-platform", std::env::consts::OS.parse()?);
    let mut id = installation
        .to_string()
        .parse::<tokio_tungstenite::tungstenite::http::HeaderValue>()?;
    id.set_sensitive(true);
    headers.insert("x-mellow-installation", id);
    let mut socket = connect(request, super::proxy_tls()?)
        .await?
        .context("This device is not allowed to join the test.")?;
    let Some(Ok(Message::Binary(data))) = timeout(IO, socket.next()).await? else {
        anyhow::bail!("No test profile received.")
    };
    verify(Zeroizing::new(data.to_vec()), endpoint, scope)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Binding, Key};
    use mellow_wire::Stream;

    #[test]
    fn only_a_specific_secure_trial_can_issue_the_profile() {
        let endpoint = "wss://lab.example:9443/v1/live";
        let scope = Id::new_v4();
        let config = format!("{endpoint}#{scope}");
        assert_eq!(target(&config).unwrap(), (endpoint, scope));
        for other in [
            "ws://127.0.0.1:9127/v1/live",
            "wss://example.test/other",
            "wss://x@lab.example/v1/live",
        ] {
            assert!(target(&format!("{other}#{scope}")).is_err());
        }
        assert!(target(endpoint).is_err());
        assert!(target(&format!("{endpoint}#{}", Id::nil())).is_err());
        let profile = Profile {
            endpoint: endpoint.into(),
            key: Key::generate().encode(),
            token: "A".repeat(43),
            binding: Binding {
                device: Id::new_v4(),
                stream: Stream {
                    scope,
                    server: Id::new_v4(),
                    epoch: Id::new_v4(),
                },
            },
        };
        let bytes = || Zeroizing::new(serde_json::to_vec(&profile).unwrap());
        assert!(verify(bytes(), endpoint, scope).is_ok());
        assert!(verify(bytes(), "wss://different.example/v1/live", scope).is_err());
        assert!(verify(bytes(), endpoint, Id::new_v4()).is_err());
        assert!(verify(Zeroizing::new(vec![0; 16384]), endpoint, scope).is_err());
    }
}
