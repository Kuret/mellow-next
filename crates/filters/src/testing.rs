//! A list host on this machine, with real TLS. The certificate and its key
//! are in `testing/` and are good for nothing else.
use crate::fetch::{Fetcher, TestHost};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_rustls::TlsAcceptor;

const ROOT: &[u8] = include_bytes!("testing/ca.pem");

#[derive(Clone)]
pub(crate) struct Reply {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    /// Sent this many times in chunks, without a length.
    pub chunks: usize,
}

impl Reply {
    pub fn text(body: impl Into<String>) -> Self {
        Self::typed("text/plain; charset=utf-8", body.into())
    }
    pub fn typed(kind: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            headers: vec![("Content-Type", kind.into())],
            body: body.into(),
            chunks: 0,
        }
    }
    pub fn status(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
            chunks: 0,
        }
    }
    pub fn redirect(to: impl Into<String>) -> Self {
        Self::status(302).header("Location", to)
    }
    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Seen {
    pub path: String,
    /// The request as it arrived, in lower case.
    pub head: String,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
    }
}

#[derive(Default)]
struct Site {
    pages: BTreeMap<String, Reply>,
    seen: Vec<Seen>,
    /// Bytes of bodies in chunks that the client let us send.
    sent: usize,
}

pub(crate) struct Server {
    port: u16,
    site: Arc<Mutex<Site>>,
}

impl Server {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from_pem_slice(include_bytes!("testing/server.pem")).unwrap()],
                PrivateKeyDer::from_pem_slice(include_bytes!("testing/server.key")).unwrap(),
            )
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let site = Arc::new(Mutex::new(Site::default()));
        let shared = site.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (acceptor, site) = (acceptor.clone(), shared.clone());
                tokio::spawn(async move {
                    if let Ok(mut stream) = acceptor.accept(stream).await {
                        while serve(&mut stream, &site).await.is_some() {}
                    }
                });
            }
        });
        Self { port, site }
    }

    pub fn url(&self, host: &str, path: &str) -> String {
        format!("https://{host}:{}{path}", self.port)
    }
    pub fn set(&self, path: &str, reply: Reply) {
        self.site.lock().unwrap().pages.insert(path.into(), reply);
    }
    pub fn seen(&self) -> Vec<Seen> {
        self.site.lock().unwrap().seen.clone()
    }
    pub fn sent(&self) -> usize {
        self.site.lock().unwrap().sent
    }
    /// The paths asked for since the last call.
    pub fn take(&self) -> Vec<String> {
        let seen = std::mem::take(&mut self.site.lock().unwrap().seen);
        seen.into_iter().map(|seen| seen.path).collect()
    }
}

async fn serve<S>(stream: &mut S, site: &Mutex<Site>) -> Option<()>
where
    S: AsyncReadExt + AsyncWriteExt + Unpin,
{
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.ok()?);
    }
    let head = String::from_utf8(head).ok()?;
    let path = head.split(' ').nth(1)?.to_owned();
    let seen = Seen {
        path: path.clone(),
        head: head.to_ascii_lowercase(),
    };
    let reply = {
        let mut site = site.lock().unwrap();
        let reply = site.pages.get(&path).cloned();
        let mut reply = reply.unwrap_or_else(|| Reply::status(404));
        let etag = reply.headers.iter().find(|(name, _)| *name == "ETag");
        if reply.status == 200
            && etag.is_some_and(|(_, etag)| {
                seen.header("if-none-match") == Some(&etag.to_ascii_lowercase())
            })
        {
            reply = Reply::status(304);
        }
        site.seen.push(seen);
        reply
    };
    let mut out = format!("HTTP/1.1 {} Test\r\n", reply.status);
    for (name, value) in &reply.headers {
        out += &format!("{name}: {value}\r\n");
    }
    out += &match reply.chunks {
        0 => format!("Content-Length: {}\r\n\r\n", reply.body.len()),
        _ => "Transfer-Encoding: chunked\r\n\r\n".into(),
    };
    stream.write_all(out.as_bytes()).await.ok()?;
    if reply.chunks == 0 {
        stream.write_all(&reply.body).await.ok()?;
    } else {
        for _ in 0..reply.chunks {
            let size = format!("{:x}\r\n", reply.body.len());
            stream.write_all(size.as_bytes()).await.ok()?;
            stream.write_all(&reply.body).await.ok()?;
            stream.write_all(b"\r\n").await.ok()?;
            site.lock().unwrap().sent += reply.body.len();
        }
        stream.write_all(b"0\r\n\r\n").await.ok()?;
    }
    stream.flush().await.ok()
}

/// `lists.test` and `other.test` count as public, the others as private.
pub(crate) fn fetcher() -> Fetcher {
    let hosts = [
        ("lists.test", true),
        ("other.test", true),
        ("home.test", false),
        ("inner.test", false),
    ];
    Fetcher::testing(
        hosts
            .into_iter()
            .map(|(name, public)| (name.into(), TestHost { public }))
            .collect(),
        reqwest::Certificate::from_pem(ROOT).unwrap(),
    )
}
