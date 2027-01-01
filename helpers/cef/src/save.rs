//! A submitted login that waits for the owner's answer. The values stay in
//! the document's isolated world until Take. This process holds only an
//! opaque ticket and the field roles until then.
use super::{
    edits::private::{OFFERED, RELEASED},
    *,
};
use mellow_surface::forms::{Document, MAX_VALUE, Purpose, Role, Secret, Target, Values};
use serde_json::{Value as Json, json};
use zeroize::Zeroizing;

const LIMIT: Duration = Duration::from_secs(120);
/// How long an offer may wait for the browser to confirm the document.
const SETTLE: Duration = Duration::from_secs(5);
/// How long the document may take to release a login after consent.
const RELEASE: Duration = Duration::from_secs(5);

pub(super) struct Offer {
    pub ticket: u64,
    /// The name of this login inside its isolated world.
    pub id: u64,
    pub source: Target,
    step: Step,
    made: Instant,
    until: Instant,
}

enum Step {
    Found,
    Asked,
    Taken(Instant),
}

pub(super) enum Message {
    Offered {
        page: u64,
        offer: String,
    },
    Released {
        page: u64,
        ticket: u64,
        login: Option<(Secret, Secret)>,
    },
}

/// Copy a value once, into memory that is erased afterwards.
fn secret(text: &CefString) -> Option<Secret> {
    let units = text.as_slice().unwrap_or_default();
    if units.len() > MAX_VALUE {
        return None;
    }
    // Reserve for the longest encoding. Growth would leave a copy behind.
    let mut bytes = Zeroizing::new(Vec::with_capacity(units.len() * 3));
    let mut buffer = Zeroizing::new([0; 4]);
    for c in char::decode_utf16(units.iter().copied()) {
        bytes.extend_from_slice(c.ok()?.encode_utf8(&mut *buffer).as_bytes());
    }
    Secret::new(std::mem::take(&mut *bytes)).ok()
}

/// Read a message of the private channel. None for anything else or for a
/// message that no installation of ours could have sent.
pub(super) fn message(frame: Option<&Frame>, message: &ProcessMessage) -> Option<Message> {
    let name = CefString::from(&message.name()).to_string();
    if ![OFFERED, RELEASED].contains(&name.as_str())
        || !frame.is_some_and(|f| f.is_valid() == 1 && f.is_main() == 1)
    {
        return None;
    }
    let args = message.argument_list()?;
    let number = |index| u64::try_from(args.int(index)).ok();
    let page = number(0)?;
    if name == OFFERED {
        let offer = CefString::from(&args.string(1)).to_string();
        return (args.size() == 2 && offer.len() <= 8192)
            .then_some(Message::Offered { page, offer });
    }
    let read = |index| secret(&CefString::from(&args.string(index)));
    Some(Message::Released {
        page,
        ticket: number(1)?,
        login: if args.size() == 4 {
            read(2).zip(read(3))
        } else {
            None
        },
    })
}

impl Offer {
    /// The document comes from the browser process, never from the message.
    pub fn read(text: &str, document: &Document, ticket: u64, now: Instant) -> Option<Self> {
        let mut offer: Json = serde_json::from_str(text).ok()?;
        let id = offer["id"].as_u64().filter(|id| *id != 0)?;
        let left = Duration::from_millis(offer["remaining"].as_f64()?.max(0.) as u64);
        let source = offer["source"].as_object_mut()?;
        source.insert("document".into(), json!(document));
        let source: Target = serde_json::from_value(offer["source"].take()).ok()?;
        let password = match source.purpose {
            Purpose::SignIn => Role::CurrentPassword,
            Purpose::NewAccount | Purpose::Change => Role::NewPassword,
            _ => return None,
        };
        (source.valid()
            && source.document.top_level()
            && source.fields.len() == 2
            && source.roles() == [Role::Username, password])
        .then(|| Self {
            ticket,
            id,
            source,
            step: Step::Found,
            made: now,
            until: now + left.min(LIMIT),
        })
    }

    pub fn expired(&self, now: Instant) -> bool {
        now >= self.until
            || match self.step {
                Step::Found => now.duration_since(self.made) >= SETTLE,
                Step::Asked => false,
                Step::Taken(at) => now.duration_since(at) >= RELEASE,
            }
    }

    pub fn taken(&self) -> bool {
        matches!(self.step, Step::Taken(_))
    }

    /// True once, when the browser confirms the document of a new offer.
    pub fn ask(&mut self) -> bool {
        let new = matches!(self.step, Step::Found);
        if new {
            self.step = Step::Asked;
        }
        new
    }

    /// True once. A ticket never releases a login twice.
    pub fn take(&mut self, now: Instant) -> bool {
        let ready = matches!(self.step, Step::Asked) && !self.expired(now);
        if ready {
            self.step = Step::Taken(now);
        }
        ready
    }

    pub fn values(self, (username, password): (Secret, Secret)) -> Option<Values> {
        if username.expose().is_empty() || password.expose().is_empty() {
            return None;
        }
        Some(
            self.source
                .roles()
                .into_iter()
                .zip([username, password])
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> Document {
        Document {
            generation: 7,
            top: 3,
            frame: 3,
            frame_id: 0,
            top_origin: "https://login.example.test".into(),
            origin: "https://login.example.test".into(),
        }
    }

    fn offer(purpose: &str, roles: &[&str]) -> Json {
        let fields: Vec<_> = (1..)
            .zip(roles)
            .map(|(id, role)| json!({"id":id,"role":role,"min":null,"max":null,"patterned":false}))
            .collect();
        json!({"id":1,"remaining":90000.5,
            "source":{"revision":2,"id":4,"purpose":purpose,"fields":fields}})
    }

    fn read(offer: &Json) -> Option<Offer> {
        Offer::read(&offer.to_string(), &document(), 5, Instant::now())
    }

    #[test]
    fn an_offer_names_one_username_and_one_password_in_our_document() {
        let sign_in = offer("SignIn", &["Username", "CurrentPassword"]);
        let found = read(&sign_in).unwrap();
        assert_eq!(found.source.document, document());
        assert!(read(&offer("NewAccount", &["Username", "NewPassword"])).is_some());
        for (purpose, roles) in [
            ("SignIn", &["Username", "NewPassword"][..]),
            ("SignIn", &["Username"]),
            ("SignIn", &["CurrentPassword", "Username"]),
            ("SignIn", &["Username", "CurrentPassword", "Code"]),
            ("Code", &["Username", "CurrentPassword"]),
        ] {
            assert!(read(&offer(purpose, roles)).is_none());
        }
        for (key, value) in [
            ("id", json!(0)),
            ("remaining", json!(null)),
            ("source", json!([])),
        ] {
            let mut changed = sign_in.clone();
            changed[key] = value;
            assert!(read(&changed).is_none());
        }
        // A document in the message is replaced, and an unknown key refused.
        let mut forged = sign_in.clone();
        forged["source"]["document"] = json!({"origin":"https://unrelated.test"});
        assert_eq!(read(&forged).unwrap().source.document, document());
        forged["source"]["password"] = "x".into();
        assert!(read(&forged).is_none());
    }

    #[test]
    fn a_ticket_releases_once_after_the_question_and_before_it_expires() {
        let now = Instant::now();
        let text = offer("SignIn", &["Username", "CurrentPassword"]).to_string();
        let mut found = Offer::read(&text, &document(), 5, now).unwrap();
        assert!(!found.take(now));
        assert!(found.expired(now + SETTLE));
        assert!(found.ask() && !found.ask());
        assert!(!found.expired(now + SETTLE));
        assert!(found.expired(now + LIMIT));
        assert!(!found.take(now + LIMIT));
        assert!(found.take(now) && !found.take(now));
        assert!(found.expired(now + RELEASE));
    }

    #[test]
    fn values_keep_their_text_and_reject_broken_or_long_ones() {
        let value = secret(&CefString::from("pässwörd €𝄞")).unwrap();
        assert!(value.expose() == "pässwörd €𝄞".as_bytes());
        assert!(secret(&CefString::from("x".repeat(MAX_VALUE).as_str())).is_some());
        assert!(secret(&CefString::from("€".repeat(MAX_VALUE).as_str())).is_none());
        assert!(secret(&CefString::from("x".repeat(MAX_VALUE + 1).as_str())).is_none());
    }
}
