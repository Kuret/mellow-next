//! The only component that downloads lists. It runs in the shell, outside
//! every engine, and has no access to a profile, cookies or a page address.
//! The list host still sees the device's IP address.
use crate::FetchError;
use flate2::read::GzDecoder;
use futures_util::StreamExt;
use reqwest::{
    Client, StatusCode, dns,
    header::{self, HeaderMap, HeaderValue},
    redirect, tls,
};
#[cfg(any(test, target_os = "android"))]
use std::sync::Arc;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};
use url::{Host, Url};

/// The limit for one list, with everything it includes.
pub(crate) const LIST_LIMIT: usize = 16 * 1024 * 1024;
/// Different files that one list may include.
const INCLUDES: usize = 32;
const REDIRECTS: usize = 5;
/// Says nothing about the browser, the version or the platform.
const AGENT: &str = "Mozilla/5.0";

/// One downloaded file. A list without `!#include` has one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Part {
    pub etag: Option<String>,
    pub text: String,
}

/// Files by address.
pub(crate) type Parts = BTreeMap<String, Part>;

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Document {
    /// The list with every include in its place.
    pub text: String,
    pub parts: Parts,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Fetched {
    Unchanged,
    New(Document),
}

/// Who chose the address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Origin {
    /// Our catalogue. Its hosts are public, whatever DNS says, and we chose
    /// them, so they may see which version of a list we have.
    Catalog,
    /// The owner, who may keep a list on their own network. An ETag can be
    /// unique to one browser. Nobody vetted this host, so it never gets one
    /// back: every request fetches the whole text, and we compare it here.
    Owner,
}

/// Check an address before it is saved or requested.
pub(crate) fn address(raw: &str) -> Result<Url, FetchError> {
    let mut url = Url::parse(raw.trim()).map_err(|_| FetchError::Address)?;
    let ok = raw.len() <= 2048
        && url.scheme() == "https"
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none();
    if !ok {
        return Err(FetchError::Address);
    }
    url.set_fragment(None);
    Ok(url)
}

/// Every address that is not on the public internet.
fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => private_v4(ip),
        IpAddr::V6(ip) => {
            let s = ip.segments();
            // Addresses that carry an IPv4 address inside: mapped, NAT64, 6to4.
            let v4 = |high: u16, low: u16| {
                let [a, b] = high.to_be_bytes();
                let [c, d] = low.to_be_bytes();
                Ipv4Addr::new(a, b, c, d)
            };
            if let Some(ip) = ip.to_ipv4_mapped() {
                return private_v4(ip);
            }
            if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                return private_v4(v4(s[6], s[7]));
            }
            if s[0] == 0x2002 {
                return private_v4(v4(s[1], s[2]));
            }
            // Only 2000::/3 is public. Documentation and benchmarking are not.
            s[0] & 0xe000 != 0x2000
                || s[..2] == [0x2001, 0xdb8]
                || s[..3] == [0x2001, 2, 0]
                || ip == Ipv6Addr::LOCALHOST
        }
    }
}

fn private_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (18..20).contains(&b))
}

/// Resolves names, and hides private addresses from a public request.
#[derive(Clone, Default)]
struct Resolver {
    public_only: bool,
    #[cfg(test)]
    hosts: Arc<BTreeMap<String, TestHost>>,
}

/// A name that exists only in a test. All of them are on this machine, so
/// the test says which of them count as public.
#[cfg(test)]
#[derive(Clone, Copy)]
pub(crate) struct TestHost {
    pub public: bool,
}

impl Resolver {
    /// Addresses, with whether each is private.
    async fn lookup(&self, name: &str) -> io::Result<Vec<(SocketAddr, bool)>> {
        #[cfg(test)]
        return self
            .hosts
            .get(name)
            .map(|host| vec![((Ipv4Addr::LOCALHOST, 0).into(), !host.public)])
            .ok_or_else(|| io::ErrorKind::NotFound.into());
        #[cfg(not(test))]
        Ok(tokio::net::lookup_host((name, 0))
            .await?
            .map(|at| (at, private(at.ip())))
            .collect())
    }
}

impl dns::Resolve for Resolver {
    fn resolve(&self, name: dns::Name) -> dns::Resolving {
        let this = self.clone();
        Box::pin(async move {
            let found = this.lookup(name.as_str()).await?;
            let usable: Vec<_> = found
                .into_iter()
                .filter(|(_, private)| !(this.public_only && *private))
                .map(|(at, _)| at)
                .collect();
            if usable.is_empty() {
                return Err("This name has no usable address.".into());
            }
            Ok(Box::new(usable.into_iter()) as dns::Addrs)
        })
    }
}

#[derive(Clone, Default)]
pub(crate) struct Fetcher {
    resolver: Resolver,
    #[cfg(test)]
    roots: Vec<reqwest::Certificate>,
}

impl Fetcher {
    #[cfg(test)]
    pub fn testing(hosts: BTreeMap<String, TestHost>, root: reqwest::Certificate) -> Self {
        Self {
            resolver: Resolver {
                public_only: false,
                hosts: Arc::new(hosts),
            },
            roots: vec![root],
        }
    }

    fn client(&self, public_only: bool) -> reqwest::Result<Client> {
        let builder = Client::builder();
        // This library runs in its own JNA module without a Java trust
        // manager. Use the same Mozilla trust anchors as the updater.
        #[cfg(target_os = "android")]
        let builder = {
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("the provider supports the default versions")
            .with_root_certificates(rustls::RootCertStore::from_iter(
                webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
            ))
            .with_no_client_auth();
            builder.tls_backend_preconfigured(config)
        };
        #[cfg(test)]
        let builder = builder.tls_certs_only(self.roots.clone());
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        builder
            .https_only(true)
            .tls_version_min(tls::Version::TLS_1_2)
            .redirect(redirect::Policy::none())
            .no_proxy()
            .referer(false)
            .user_agent(AGENT)
            .default_headers(headers)
            .dns_resolver(Resolver {
                public_only,
                #[cfg(test)]
                hosts: self.resolver.hosts.clone(),
            })
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(180))
            .build()
    }

    /// Download a list and what it includes. `known` holds the files of the
    /// copy we have, for the requests that can answer "not modified".
    pub async fn list(
        &self,
        url: &Url,
        origin: Origin,
        known: &Parts,
    ) -> Result<Fetched, FetchError> {
        // New connections for each list. Kept ones, or a resumed TLS session,
        // would let a host link the requests of one browser.
        let mut visit = Visit {
            resolver: &self.resolver,
            public: self.client(true).map_err(|_| FetchError::Offline)?,
            any: self.client(false).map_err(|_| FetchError::Offline)?,
            public_only: origin == Origin::Catalog,
            validators: origin == Origin::Catalog,
            known,
            parts: Parts::new(),
            changed: false,
        };
        let folder = url.join(".").map_err(|_| FetchError::Address)?;
        visit.part(url).await?;
        let mut text = String::new();
        let mut read = 0;
        // Depth first, in the order of the text. `open` holds the files we
        // are inside of, with the rest of each.
        let mut open = vec![(url.clone(), 0usize)];
        while let Some((at, offset)) = open.pop() {
            let part = &visit.parts[at.as_str()].text;
            let Some(line) = part[offset..].split_inclusive('\n').next() else {
                continue;
            };
            // Files that include each other many times can grow without limit,
            // even when they add no text.
            read += line.len();
            if read > 2 * LIST_LIMIT {
                return Err(FetchError::TooLarge);
            }
            let next = (at.clone(), offset + line.len());
            let Some(name) = include(line) else {
                text.push_str(line);
                if !line.ends_with('\n') {
                    text.push('\n');
                }
                if text.len() > LIST_LIMIT {
                    return Err(FetchError::TooLarge);
                }
                open.push(next);
                continue;
            };
            let target = inside(&folder, &at, name)
                .filter(|target| target != &at && !open.iter().any(|(url, _)| url == target));
            open.push(next);
            let Some(target) = target else {
                // A comment in its place keeps the line visible.
                text.push_str("! Not included: another folder, or itself\n");
                continue;
            };
            if !visit.parts.contains_key(target.as_str()) {
                if visit.parts.len() > INCLUDES {
                    return Err(FetchError::TooLarge);
                }
                visit.part(&target).await?;
            }
            open.push((target, 0));
        }
        let same_files =
            || visit.parts.keys().collect::<BTreeSet<_>>() == known.keys().collect::<BTreeSet<_>>();
        if !visit.changed && same_files() {
            return Ok(Fetched::Unchanged);
        }
        Ok(Fetched::New(Document {
            text,
            parts: visit.parts,
        }))
    }
}

fn include(line: &str) -> Option<&str> {
    let name = line.strip_prefix("!#include")?;
    name.starts_with([' ', '\t']).then(|| name.trim())
}

/// An include may name a file in the folder of the list, or below it.
fn inside(folder: &Url, from: &Url, name: &str) -> Option<Url> {
    let url = from.join(name).ok()?;
    let path = url.path().to_ascii_lowercase();
    let ok = url.origin() == folder.origin()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.path().starts_with(folder.path())
        // A server may decode these after we compared the folders.
        && !path.contains("%2f")
        && !path.contains("%5c");
    ok.then_some(url)
}

struct Visit<'a> {
    resolver: &'a Resolver,
    public: Client,
    any: Client,
    /// Once one public host took part, no private one may follow.
    public_only: bool,
    /// Send ETags back, and keep new ones.
    validators: bool,
    known: &'a Parts,
    parts: Parts,
    changed: bool,
}

impl Visit<'_> {
    async fn part(&mut self, url: &Url) -> Result<(), FetchError> {
        let known = self.known.get(url.as_str());
        let etag = known.and_then(|part| part.etag.as_deref());
        let part = match self.get(url, etag.filter(|_| self.validators)).await? {
            Some(mut part) => {
                part.etag = part.etag.filter(|_| self.validators);
                self.changed |= known.is_none_or(|known| known.text != part.text);
                part
            }
            None => known.ok_or(FetchError::Refused)?.clone(),
        };
        self.parts.insert(url.to_string(), part);
        Ok(())
    }

    /// None means that our copy is still the current one.
    async fn get(&mut self, url: &Url, etag: Option<&str>) -> Result<Option<Part>, FetchError> {
        let mut url = url.clone();
        for _ in 0..=REDIRECTS {
            let client = self.route(&url).await?;
            let mut request = client.get(url.clone());
            if let Some(etag) = etag {
                request = request.header(header::IF_NONE_MATCH, etag);
            }
            let response = request.send().await.map_err(|_| FetchError::Offline)?;
            let status = response.status();
            match status {
                StatusCode::OK => return body(response).await.map(Some),
                StatusCode::NOT_MODIFIED if etag.is_some() => return Ok(None),
                StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS => {
                    return Err(FetchError::Offline);
                }
                _ if status.is_server_error() => return Err(FetchError::Offline),
                StatusCode::MOVED_PERMANENTLY
                | StatusCode::FOUND
                | StatusCode::SEE_OTHER
                | StatusCode::TEMPORARY_REDIRECT
                | StatusCode::PERMANENT_REDIRECT => {
                    let next = response
                        .headers()
                        .get(header::LOCATION)
                        .and_then(|next| next.to_str().ok())
                        .and_then(|next| url.join(next).ok())
                        .ok_or(FetchError::Refused)?;
                    url = address(next.as_str()).map_err(|_| FetchError::Refused)?;
                }
                _ => return Err(FetchError::Refused),
            }
        }
        Err(FetchError::Refused)
    }

    /// Choose the client before anything is sent to this host.
    async fn route(&mut self, url: &Url) -> Result<Client, FetchError> {
        let private = match url.host().ok_or(FetchError::Address)? {
            // An address in numbers never passes through the resolver.
            Host::Ipv4(ip) => private(ip.into()),
            Host::Ipv6(ip) => private(ip.into()),
            Host::Domain(name) => {
                let found = self.resolver.lookup(name).await;
                let found = found.map_err(|_| FetchError::Offline)?;
                found.iter().all(|(_, private)| *private)
            }
        };
        if private && self.public_only {
            return Err(FetchError::Refused);
        }
        self.public_only |= !private;
        Ok(if private {
            self.any.clone()
        } else {
            self.public.clone()
        })
    }
}

async fn body(response: reqwest::Response) -> Result<Part, FetchError> {
    let headers = response.headers();
    let text = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let kind = text(header::CONTENT_TYPE).unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    let kind = kind.to_ascii_lowercase();
    let list =
        (kind.starts_with("text/") && kind != "text/html") || kind == "application/octet-stream";
    if !list {
        return Err(FetchError::NotAList);
    }
    let gzip = match text(header::CONTENT_ENCODING) {
        None | Some("" | "identity") => false,
        Some("gzip" | "x-gzip") => true,
        Some(_) => return Err(FetchError::NotAList),
    };
    let etag = text(header::ETAG)
        .filter(|etag| (3..=256).contains(&etag.len()))
        .map(str::to_owned);
    if response
        .content_length()
        .is_some_and(|n| n > LIST_LIMIT as u64)
    {
        return Err(FetchError::TooLarge);
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| FetchError::Offline)?;
        if bytes.len() + chunk.len() > LIST_LIMIT {
            return Err(FetchError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    if gzip {
        bytes = unpack(&bytes)?;
    }
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.trim_start().starts_with('<') {
        return Err(FetchError::NotAList);
    }
    Ok(Part {
        etag,
        text: text.to_owned(),
    })
}

/// A small file can unpack to an endless one, so stop at the same limit.
fn unpack(bytes: &[u8]) -> Result<Vec<u8>, FetchError> {
    let mut text = Vec::new();
    GzDecoder::new(bytes)
        .take(LIST_LIMIT as u64 + 1)
        .read_to_end(&mut text)
        .map_err(|_| FetchError::NotAList)?;
    if text.len() > LIST_LIMIT {
        return Err(FetchError::TooLarge);
    }
    Ok(text)
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;
