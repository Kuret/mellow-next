//! A length-delimited metadata frame followed immediately by the declared
//! bytes. Never pass the body through JSON, even for an all-text value.
use super::*;
use anyhow::{Result, bail, ensure};
use std::io::{Read, Write};

const MAX_HEADER: usize = 32768;
type Lengths = Vec<(Role, usize)>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Request {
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
        lengths: Lengths,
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

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Reply {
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
        lengths: Lengths,
    },
}

fn write(header: &impl Serialize, values: &[(Role, Secret)], out: &mut impl Write) -> Result<()> {
    let bytes = serde_json::to_vec(header)?;
    ensure!(bytes.len() <= MAX_HEADER, "Oversized form header.");
    out.write_all(&(bytes.len() as u32).to_le_bytes())?;
    out.write_all(&bytes)?;
    for (_, value) in values {
        out.write_all(value.expose())?;
    }
    out.flush()?;
    Ok(())
}

fn read<T: serde::de::DeserializeOwned>(input: &mut impl Read) -> Result<T> {
    let mut size = [0; 4];
    input.read_exact(&mut size)?;
    let len = u32::from_le_bytes(size) as usize;
    ensure!(len <= MAX_HEADER, "Oversized form header.");
    let mut bytes = zeroize::Zeroizing::new(vec![0; len]);
    input.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("Invalid form header."))
}

fn lengths(values: &Values) -> Lengths {
    values.iter().map(|(r, v)| (*r, v.expose().len())).collect()
}

fn values(input: &mut impl Read, lengths: Lengths) -> Result<Values> {
    ensure!(
        lengths.iter().all(|(_, len)| *len <= MAX_VALUE),
        "Oversized private value."
    );
    lengths
        .into_iter()
        .map(|(role, len)| Ok((role, Secret::read(input, len)?)))
        .collect()
}

pub(super) fn capture_roles(mut roles: impl Iterator<Item = Role>) -> bool {
    roles.next() == Some(Role::Username)
        && matches!(
            roles.next(),
            None | Some(Role::CurrentPassword | Role::NewPassword)
        )
        && roles.next().is_none()
}

impl Command {
    pub fn valid(&self) -> bool {
        match self {
            Self::Watch { generation, .. } => *generation != 0,
            Self::Prepare { ticket, target } | Self::Capture { ticket, target } => {
                *ticket != 0 && target.valid()
            }
            Self::Fill {
                ticket,
                target,
                values,
            } => {
                *ticket != 0
                    && target.valid()
                    && values.iter().map(|(r, _)| *r).eq(target.roles())
                    && values.iter().all(|(_, v)| !v.expose().is_empty())
            }
            Self::InspectUsername { ticket } | Self::Take { ticket } | Self::Drop { ticket } => {
                *ticket != 0
            }
        }
    }

    pub fn write(self, out: &mut impl Write) -> Result<()> {
        ensure!(self.valid(), "Invalid form command.");
        let message = match self {
            Self::Watch {
                forms,
                submits,
                generation,
            } => Request::Watch {
                forms,
                submits,
                generation,
            },
            Self::Prepare { ticket, target } => Request::Prepare { ticket, target },
            Self::Fill {
                ticket,
                target,
                values,
            } => {
                return write(
                    &Request::Fill {
                        ticket,
                        target,
                        lengths: lengths(&values),
                    },
                    &values,
                    out,
                );
            }
            Self::Capture { ticket, target } => Request::Capture { ticket, target },
            Self::InspectUsername { ticket } => Request::InspectUsername { ticket },
            Self::Take { ticket } => Request::Take { ticket },
            Self::Drop { ticket } => Request::Drop { ticket },
        };
        write(&message, &[], out)
    }

    pub fn read(input: &mut impl Read) -> Result<Self> {
        let command = match read(input)? {
            Request::Watch {
                forms,
                submits,
                generation,
            } => Self::Watch {
                forms,
                submits,
                generation,
            },
            Request::Prepare { ticket, target } => Self::Prepare { ticket, target },
            Request::Fill {
                ticket,
                target,
                lengths,
            } => {
                if ticket == 0
                    || !target.valid()
                    || !lengths.iter().map(|(r, _)| *r).eq(target.roles())
                {
                    bail!("Invalid private transfer.");
                }
                Self::Fill {
                    ticket,
                    target,
                    values: values(input, lengths)?,
                }
            }
            Request::Capture { ticket, target } => Self::Capture { ticket, target },
            Request::InspectUsername { ticket } => Self::InspectUsername { ticket },
            Request::Take { ticket } => Self::Take { ticket },
            Request::Drop { ticket } => Self::Drop { ticket },
        };
        ensure!(command.valid(), "Invalid form command.");
        Ok(command)
    }
}

impl Event {
    pub fn write(&self, out: &mut impl Write) -> Result<()> {
        ensure!(self.valid(), "Invalid form event.");
        let message = match self {
            Self::Capabilities(c) => Reply::Capabilities(*c),
            Self::Field(found) => Reply::Field(found.clone()),
            Self::Forms {
                document,
                revision,
                forms,
                overflow,
            } => Reply::Forms {
                document: document.clone(),
                revision: *revision,
                forms: forms.clone(),
                overflow: *overflow,
            },
            Self::Prepared { ticket, target } => Reply::Prepared {
                ticket: *ticket,
                target: target.clone(),
            },
            Self::Filled { ticket, roles } => Reply::Filled {
                ticket: *ticket,
                roles: roles.clone(),
            },
            Self::Refused { ticket, reason } => Reply::Refused {
                ticket: *ticket,
                reason: *reason,
            },
            Self::Submitted { ticket, source } => Reply::Submitted {
                ticket: *ticket,
                source: source.clone(),
            },
            Self::Values { ticket, values } => {
                return write(
                    &Reply::Values {
                        ticket: *ticket,
                        lengths: lengths(values),
                    },
                    values,
                    out,
                );
            }
        };
        write(&message, &[], out)
    }

    pub fn read(input: &mut impl Read) -> Result<Self> {
        let event = match read(input)? {
            Reply::Capabilities(c) => Self::Capabilities(c),
            Reply::Field(found) => Self::Field(found),
            Reply::Forms {
                document,
                revision,
                forms,
                overflow,
            } => Self::Forms {
                document,
                revision,
                forms,
                overflow,
            },
            Reply::Prepared { ticket, target } => Self::Prepared { ticket, target },
            Reply::Filled { ticket, roles } => Self::Filled { ticket, roles },
            Reply::Refused { ticket, reason } => Self::Refused { ticket, reason },
            Reply::Submitted { ticket, source } => Self::Submitted { ticket, source },
            Reply::Values { ticket, lengths } => {
                ensure!(
                    ticket != 0 && capture_roles(lengths.iter().map(|(r, _)| *r)),
                    "Invalid private reply."
                );
                Self::Values {
                    ticket,
                    values: values(input, lengths)?,
                }
            }
        };
        ensure!(event.valid(), "Invalid form event.");
        Ok(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

    fn target() -> Target {
        Target {
            document: Document {
                generation: 1,
                top: 2,
                frame: 2,
                frame_id: 0,
                top_origin: "https://site.test".into(),
                origin: "https://site.test".into(),
            },
            revision: 1,
            id: 2,
            purpose: Purpose::SignIn,
            fields: vec![Field {
                id: 1,
                role: Role::CurrentPassword,
                min: None,
                max: Some(128),
                patterned: false,
            }],
        }
    }

    #[test]
    fn fragmented_fill_keeps_values_out_of_metadata() -> Result<()> {
        let marker = b"fixture\n\x22";
        let mut bytes = vec![];
        Command::Fill {
            ticket: 1,
            target: target(),
            values: vec![(Role::CurrentPassword, Secret::new(marker.to_vec())?)],
        }
        .write(&mut bytes)?;
        assert!(bytes.ends_with(marker));
        assert!(!String::from_utf8_lossy(&bytes[..bytes.len() - marker.len()]).contains("fixture"));
        for len in 0..bytes.len() {
            assert!(Command::read(&mut &bytes[..len]).is_err());
        }
        let Command::Fill {
            ticket: 1,
            target: t,
            values,
        } = Command::read(&mut BufReader::with_capacity(1, &bytes[..]))?
        else {
            panic!()
        };
        assert_eq!(t, target());
        assert!(values[0].1.expose() == marker);
        assert!(Event::read(&mut &bytes[..]).is_err());
        Ok(())
    }

    #[test]
    fn rejects_an_invalid_announcement_before_reading_any_value() -> Result<()> {
        for lengths in [
            vec![(Role::Username, 1)],
            vec![(Role::CurrentPassword, MAX_VALUE + 1)],
            vec![(Role::CurrentPassword, 1); 2],
            vec![],
        ] {
            let mut bytes = vec![];
            write(
                &Request::Fill {
                    ticket: 1,
                    target: target(),
                    lengths,
                },
                &[],
                &mut bytes,
            )?;
            bytes.push(42);
            let mut input = &bytes[..];
            assert!(Command::read(&mut input).is_err());
            assert_eq!(input, &[42]);
        }
        let mut input = &[255u8; 4][..];
        assert!(Command::read(&mut input).is_err());
        for body in [
            r#"{"Take":{"ticket":1,"ticket":2}}"#,
            r#"{"Take":{"ticket":1,"extra":2}}"#,
            r#"{"fixture":1}"#,
        ] {
            let bytes = [
                (body.len() as u32).to_le_bytes().as_slice(),
                body.as_bytes(),
            ]
            .concat();
            let error = Command::read(&mut &bytes[..]).err().unwrap();
            assert!(!error.to_string().contains("fixture"));
        }
        Ok(())
    }

    #[test]
    fn return_channel_excludes_codes() -> Result<()> {
        for role in [Role::Code, Role::CurrentPassword] {
            let event = Event::Values {
                ticket: 2,
                values: vec![
                    (Role::Username, Secret::new(vec![])?),
                    (role, Secret::new(vec![42])?),
                ],
            };
            let mut bytes = vec![];
            if role == Role::Code {
                assert!(event.write(&mut bytes).is_err());
                assert!(bytes.is_empty());
            } else {
                event.write(&mut bytes)?;
                assert!(matches!(
                    Event::read(&mut &bytes[..])?,
                    Event::Values { ticket: 2, .. }
                ));
            }
        }
        Ok(())
    }

    #[test]
    fn origins_are_canonical_and_top_level_identity_cannot_be_forged() {
        for origin in [
            "http://site.test",
            "https://user@site.test",
            "https://site.test/",
            "https://SITE.test",
            "file:///",
        ] {
            let mut doc = target().document;
            doc.origin = origin.into();
            doc.top_origin = origin.into();
            assert!(!doc.valid());
        }
        let mut doc = target().document;
        doc.frame += 1;
        assert!(!doc.valid());
        doc.frame_id = 1;
        assert!(doc.valid() && !doc.top_level());
    }
}
