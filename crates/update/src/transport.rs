//! TUF fetches have their own HTTPS client with no cookies, credentials,
//! redirects or access to the browser's profile. Only the configured release
//! directories may be fetched. Local rehearsal uses a separate transport.
use anyhow::{Result, ensure};
use futures_util::{StreamExt, stream};
use reqwest::{Client, StatusCode, redirect, tls::Version};
use std::time::Duration;
use sync_wrapper::SyncStream;
use tough::{Transport, TransportError, TransportErrorKind as Kind, TransportStream, async_trait};
use url::Url;

const METADATA_LIMIT: u64 = 1024 * 1024;
pub(super) const PACKAGE_LIMIT: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(super) struct Https {
    client: Client,
    base: Url,
}

impl Https {
    pub fn new(base: &Url) -> Result<Self> {
        ensure!(
            base.scheme() == "https"
                && base.host().is_some()
                && base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none()
                && base.path().ends_with('/')
                && base.path().bytes().all(|c| c == b'/' || path_char(c)),
            "Use an HTTPS release directory ending in a slash."
        );
        let builder = Client::builder();
        // This library runs in its own JNA module without a Java trust
        // manager. Use the same Mozilla trust anchors as relay connections.
        #[cfg(target_os = "android")]
        let builder = {
            let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_root_certificates(rustls::RootCertStore::from_iter(
                webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
            ))
            .with_no_client_auth();
            builder.tls_backend_preconfigured(config)
        };
        let client = builder
            .https_only(true)
            .tls_version_min(Version::TLS_1_3)
            .redirect(redirect::Policy::none())
            .no_proxy()
            .referer(false)
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(1800))
            .build()?;
        Ok(Self {
            client,
            base: base.clone(),
        })
    }

    fn limit(&self, url: &Url) -> Option<u64> {
        let path = url.as_str().strip_prefix(self.base.as_str())?;
        let (directory, name) = path.split_once('/')?;
        if name.is_empty()
            || name.len() > 200
            || !name.bytes().all(path_char)
            || name.starts_with('.')
        {
            return None;
        }
        match directory {
            "metadata" if name.ends_with(".json") => Some(METADATA_LIMIT),
            "targets" => Some(PACKAGE_LIMIT),
            _ => None,
        }
    }

    async fn request(&self, url: &Url) -> Result<TransportStream, TransportError> {
        let error = || TransportError::new(Kind::Other, url);
        let limit = self.limit(url).ok_or_else(error)?;
        let response = self
            .client
            .get(url.clone())
            .send()
            .await
            .map_err(|e| TransportError::new_with_cause(Kind::Other, url, e))?;
        match response.status() {
            StatusCode::NOT_FOUND => return Err(TransportError::new(Kind::FileNotFound, url)),
            StatusCode::OK if response.content_length().is_none_or(|n| n <= limit) => {}
            _ => return Err(error()),
        }
        let url = url.clone();
        let mut left = limit;
        let chunks = response.bytes_stream().map(move |next| {
            let chunk = next.map_err(|e| TransportError::new_with_cause(Kind::Other, &url, e))?;
            left = left
                .checked_sub(chunk.len() as u64)
                .ok_or_else(|| TransportError::new(Kind::Other, &url))?;
            Ok(chunk)
        });
        Ok(Box::pin(SyncStream::new(chunks)))
    }
}

fn path_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_')
}

#[async_trait]
impl Transport for Https {
    async fn fetch(&self, url: Url) -> Result<TransportStream, TransportError> {
        // tough treats a failure to open the *next* root like a missing
        // file. Surface TLS and HTTP failures on the stream instead, so
        // only a 404 ends root rotation normally.
        match self.request(&url).await {
            Ok(body) => Ok(body),
            Err(error) => Ok(Box::pin(stream::iter([Err(error)]))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_fixed_https_directory() {
        for input in [
            "http://updates.example.org/",
            "file:///builds/",
            "https://a@updates.example.org/",
            "https://updates.example.org/feed",
            "https://updates.example.org/?source=me",
            "https://updates.example.org/x%2Fy/",
            "https://updates.example.org/#test",
        ] {
            assert!(Https::new(&Url::parse(input).unwrap()).is_err());
        }
        let base = Url::parse("https://updates.example.org/feed/").unwrap();
        let transport = Https::new(&base).unwrap();
        for path in [
            "../metadata/1.root.json",
            "//elsewhere.example.org/feed/metadata/1.root.json",
            "targets/a%2Fb",
            "targets/a?foo",
            "targets/keys/some.pem",
            "metadata/logo",
            "metadata/.hidden.json",
            "target/1.json",
        ] {
            assert_eq!(transport.limit(&base.join(path).unwrap()), None);
        }
        assert_eq!(
            transport.limit(&base.join("metadata/3.snapshot.json").unwrap()),
            Some(METADATA_LIMIT)
        );
        assert_eq!(
            transport.limit(
                &base
                    .join("targets/ab.preview-2-Mellow-Next-Linux-x64.tar.gz")
                    .unwrap()
            ),
            Some(PACKAGE_LIMIT)
        );
    }
}
