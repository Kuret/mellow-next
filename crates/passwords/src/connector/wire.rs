use super::*;
use std::io::{Read, Write};

const MAX_CONTROL: usize = 256 * 1024;
const CONTROL: u8 = 0;
const VALUE: u8 = 1;
pub(super) struct Wire {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    id: u64,
    #[serde(flatten)]
    reply: Reply,
}

#[derive(Deserialize)]
#[serde(
    tag = "op",
    content = "data",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(super) enum Reply {
    Ready {
        protocol: String,
        helper: String,
        sdk: String,
    },
    Ok {},
    Error(Error),
    Vault {
        vault: Vault,
        snapshot: u64,
        sites: Vec<Site>,
        more: bool,
    },
    Complete {
        partial: bool,
    },
    Page(Page),
    Names(Vec<Option<String>>),
    Value {
        role: Role,
        length: usize,
    },
    Saved(ItemRef),
}

impl Wire {
    fn write(&mut self, kind: u8, payload: &[u8]) -> Result<(), Error> {
        let header = ((payload.len() + 1) as u32).to_le_bytes();
        self.writer
            .write_all(&header)
            .and_then(|_| self.writer.write_all(&[kind]))
            .and_then(|_| self.writer.write_all(payload))
            .map_err(|_| Error::Io)
    }
    fn read(&mut self, kind: u8, limit: usize) -> Result<Zeroizing<Vec<u8>>, Error> {
        let mut header = [0; 5];
        self.reader.read_exact(&mut header).map_err(|_| Error::Io)?;
        let n = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        if header[4] != kind || !(2..=limit + 1).contains(&n) {
            return Err(Error::Protocol);
        }
        let mut buf = Zeroizing::new(vec![0; n - 1]);
        self.reader.read_exact(&mut buf).map_err(|_| Error::Io)?;
        Ok(buf)
    }
    pub fn send(
        &mut self,
        op: &str,
        data: impl Serialize,
        secret: Option<&Secret>,
    ) -> Result<(), Error> {
        #[derive(Serialize)]
        struct Request<'a, T> {
            id: u64,
            op: &'a str,
            data: T,
        }
        self.id = self.id.checked_add(1).ok_or(Error::Protocol)?;
        let body = Zeroizing::new(
            serde_json::to_vec(&Request {
                id: self.id,
                op,
                data,
            })
            .map_err(|_| Error::Protocol)?,
        );
        if body.len() > MAX_CONTROL {
            return Err(Error::Invalid);
        }
        self.write(CONTROL, &body)?;
        if let Some(s) = secret {
            self.write(VALUE, s.expose())?
        }
        self.writer.flush().map_err(|_| Error::Io)
    }
    pub fn reply(&mut self) -> Result<Reply, Error> {
        let buf = self.read(CONTROL, MAX_CONTROL)?;
        let msg: Message = serde_json::from_slice(&buf).map_err(|_| Error::Protocol)?;
        if msg.id != self.id {
            return Err(Error::Protocol);
        }
        match msg.reply {
            Reply::Error(e) => Err(e),
            other => Ok(other),
        }
    }
    pub fn ok(&mut self) -> Result<(), Error> {
        match self.reply()? {
            Reply::Ok {} => Ok(()),
            _ => Err(Error::Protocol),
        }
    }
    pub fn value(&mut self, expected: Role) -> Result<Secret, Error> {
        let Reply::Value { role, length } = self.reply()? else {
            return Err(Error::Protocol);
        };
        if role != expected || !(1..=4096).contains(&length) {
            return Err(Error::Protocol);
        }
        let bytes = self.read(VALUE, length)?;
        if bytes.len() != length
            || bytes.contains(&0)
            || std::str::from_utf8(&bytes).is_err()
            || role == Role::Otp
                && (!(6..=8).contains(&length) || !bytes.iter().all(u8::is_ascii_digit))
        {
            return Err(Error::Protocol);
        }
        Ok(Secret(bytes))
    }
}
