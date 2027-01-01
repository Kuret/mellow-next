//! The site of a page is its registrable domain. The public suffix list is
//! part of this program, so no name ever leaves the device to look it up.
use std::net::Ipv4Addr;

#[derive(Debug, PartialEq)]
pub(super) struct Page {
    pub host: String,
    /// None when only the exact host can be a site: an IP address,
    /// `localhost`, a name without a dot or a public suffix itself.
    pub domain: Option<String>,
}

impl Page {
    pub fn parse(url: &str) -> Option<Self> {
        // Only the host matters here. A page with a very long address can
        // still be broken, and must still be possible to switch off.
        let start = url.find("://")? + 3;
        let end = url[start..]
            .find(['/', '?', '#'])
            .map_or(url.len(), |i| start + i);
        let page = mellow_address::page(&url[..end])?;
        let host = match page.host.strip_prefix('[') {
            Some(rest) => format!("[{}]", rest.split_once(']')?.0),
            None => page.host.split(':').next()?.trim_end_matches('.').into(),
        };
        if host.is_empty() {
            return None;
        }
        let exact = host.starts_with('[')
            || host.parse::<Ipv4Addr>().is_ok()
            || host == "localhost"
            || host.ends_with(".localhost")
            || !host.contains('.');
        let domain = (!exact)
            .then(|| psl::domain_str(&host).map(str::to_owned))
            .flatten();
        Some(Self { host, domain })
    }

    pub fn key(&self, exact: bool) -> String {
        match &self.domain {
            Some(domain) if !exact => domain.clone(),
            _ => format!("={}", self.host),
        }
    }

    pub fn storable(&self, exact: bool) -> bool {
        let key = self.key(exact);
        let host = key.strip_prefix('=');
        mellow_address::filtering::valid_host(host.unwrap_or(&key), host.is_some())
    }
}
