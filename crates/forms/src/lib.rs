//! Private sign-in traffic for one engine view. Window, Space, pane and
//! account identity stay in the shell, bound to the route and generation.
#![forbid(unsafe_code)]

mod focus;
mod reader;
pub use focus::FieldBox;
pub use reader::Reader;
mod secret;
mod wire;
pub use secret::{MAX_VALUE, Secret};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum Role {
    Username,
    CurrentPassword,
    NewPassword,
    Confirmation,
    Code,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Purpose {
    SignIn,
    Username,
    CurrentPassword,
    NewAccount,
    Change,
    Code,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub id: u64,
    pub role: Role,
    pub min: Option<u32>,
    pub max: Option<u32>,
    pub patterned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Form {
    pub id: u64,
    pub purpose: Purpose,
    pub fields: Vec<Field>,
    pub focused: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub generation: u64,
    pub top: u64,
    pub frame: u64,
    /// Zero identifies the top document.
    pub frame_id: u64,
    pub top_origin: String,
    pub origin: String,
}

impl Document {
    pub fn top_level(&self) -> bool {
        self.frame_id == 0 && self.top == self.frame && self.top_origin == self.origin
    }

    pub fn valid(&self) -> bool {
        fn canonical(origin: &str) -> bool {
            origin.len() <= 512
                && Url::parse(origin).is_ok_and(|url| {
                    url.scheme() == "https" && url.origin().ascii_serialization() == origin
                })
        }
        self.generation != 0
            && self.top != 0
            && self.frame != 0
            && canonical(&self.top_origin)
            && canonical(&self.origin)
            && (self.frame_id != 0 || self.top_level())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub document: Document,
    pub revision: u64,
    pub id: u64,
    pub purpose: Purpose,
    pub fields: Vec<Field>,
}

fn valid_fields(fields: &[Field]) -> bool {
    (1..=32).contains(&fields.len())
        && fields
            .iter()
            .enumerate()
            .all(|(i, f)| f.id != 0 && !fields[..i].iter().any(|other| other.id == f.id))
}

impl Target {
    pub fn valid(&self) -> bool {
        self.document.valid() && self.revision != 0 && self.id != 0 && valid_fields(&self.fields)
    }

    /// Saving requires exactly a username and the intended password.
    /// A confirmation, old password on a change form, or code cannot substitute.
    pub fn save_source(&self) -> bool {
        use Role::*;
        let password = match self.purpose {
            Purpose::NewAccount | Purpose::Change => NewPassword,
            Purpose::SignIn => CurrentPassword,
            _ => return false,
        };
        self.document.top_level()
            && self.valid()
            && self.fields.len() == 2
            && self.roles().contains(&Username)
            && self.roles().contains(&password)
    }

    /// Split codes consume a single value.
    pub fn roles(&self) -> Vec<Role> {
        let mut roles = Vec::new();
        for field in &self.fields {
            if !roles.contains(&field.role) {
                roles.push(field.role);
            }
        }
        roles
    }

    /// Bind an ordered subset of the reported fields to the same focused form.
    pub fn matches(&self, form: &Form) -> bool {
        let mut available = form.fields.iter();
        self.id == form.id
            && self.purpose == form.purpose
            && self
                .fields
                .iter()
                .any(|field| Some(field.id) == form.focused)
            && self
                .fields
                .iter()
                .all(|field| available.any(|candidate| candidate == field))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    pub fill: bool,
    pub capture: bool,
    pub submits: bool,
    pub frames: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Reason {
    Stale,
    Unsafe,
    Unsupported,
    Partial,
}

pub type Values = Vec<(Role, Secret)>;

pub enum Command {
    Watch {
        forms: bool,
        submits: bool,
        generation: u64,
    },
    Prepare {
        ticket: u64,
        target: Target,
    },
    Fill {
        ticket: u64,
        target: Target,
        values: Values,
    },
    Capture {
        ticket: u64,
        target: Target,
    },
    InspectUsername {
        ticket: u64,
    },
    Take {
        ticket: u64,
    },
    Drop {
        ticket: u64,
    },
}

pub enum Event {
    Capabilities(Capabilities),
    Field(FieldBox),
    Forms {
        document: Document,
        revision: u64,
        forms: Vec<Form>,
        overflow: bool,
    },
    Prepared {
        ticket: u64,
        target: Target,
    },
    Filled {
        ticket: u64,
        roles: Vec<Role>,
    },
    Refused {
        ticket: u64,
        reason: Reason,
    },
    Submitted {
        ticket: u64,
        source: Target,
    },
    Values {
        ticket: u64,
        values: Values,
    },
}

impl Event {
    pub fn valid(&self) -> bool {
        match self {
            Self::Capabilities(_) => true,
            Self::Field(found) => found.valid(),
            Self::Forms {
                document,
                revision,
                forms,
                ..
            } => {
                document.valid()
                    && *revision != 0
                    && forms.len() <= 8
                    && forms.iter().enumerate().all(|(i, form)| {
                        form.id != 0
                            && !forms[..i].iter().any(|other| other.id == form.id)
                            && valid_fields(&form.fields)
                            && form
                                .focused
                                .is_none_or(|id| form.fields.iter().any(|f| f.id == id))
                    })
            }
            Self::Prepared { ticket, target }
            | Self::Submitted {
                ticket,
                source: target,
            } => *ticket != 0 && target.valid(),
            Self::Filled { ticket, roles } => {
                *ticket != 0
                    && !roles.is_empty()
                    && roles
                        .iter()
                        .enumerate()
                        .all(|(i, role)| !roles[..i].contains(role))
            }
            Self::Refused { ticket, .. } => *ticket != 0,
            Self::Values { ticket, values } => {
                *ticket != 0 && wire::capture_roles(values.iter().map(|(r, _)| *r))
            }
        }
    }
}

/// Embed in a fresh isolated world, inside a closure.
pub fn script() -> &'static str {
    concat!(
        "const mellowWords = ",
        include_str!("../../compare/src/words.json"),
        ";\n",
        include_str!("form.js"),
        "\n"
    )
}
