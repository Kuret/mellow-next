//! A single operation owns both the engine ticket and any helper request.
//! Taking a phase before advancing it makes every reply single-use.
use super::*;
use forms::{Command, Event, Role, Target, Values};

pub(super) enum Effect {
    Engine(Command),
    Helper(Id, Request),
    Finished(String),
    Failed(&'static str),
    Wait,
}

pub(super) enum Intent {
    Fill {
        row: u64,
        once: Option<String>,
    },
    Save {
        account: Id,
        vault: connector::Vault,
        username: Option<String>,
    },
}

enum Step {
    Prepare,
    Capture,
    Take,
    Get,
    Write(Option<connector::Secret>),
    Fill,
    End,
}

pub(super) struct Operation {
    pub ticket: u64,
    pub target: Target,
    pub mode: Mode,
    pub intent: Intent,
    pub until: Instant,
    pub request: Option<u64>,
    step: Step,
}

impl Operation {
    pub fn new(ticket: u64, target: Target, mode: Mode, intent: Intent) -> Self {
        Self {
            ticket,
            target,
            mode,
            intent,
            until: Instant::now() + Duration::from_secs(60),
            request: None,
            step: Step::End,
        }
    }

    /// The vault of a confirmed save whose fill has no answer yet. An ending
    /// from outside the operation must still name it.
    pub fn saved_vault(&self) -> Option<&str> {
        match (&self.step, &self.intent) {
            (Step::Fill, Intent::Save { vault, .. }) => Some(&vault.label),
            _ => None,
        }
    }

    pub fn writing(&self) -> bool {
        matches!(self.step, Step::Write(_)) && self.request.is_some()
    }

    pub fn take(&mut self, ticket: u64, until: Instant) -> Effect {
        self.ticket = ticket;
        self.until = self.until.min(until);
        self.step = Step::Take;
        Effect::Engine(Command::Take { ticket })
    }

    pub fn start(&mut self) -> Effect {
        let ticket = self.ticket;
        let target = self.target.clone();
        if self.mode == Mode::Capture {
            self.step = Step::Capture;
            Effect::Engine(Command::Capture { ticket, target })
        } else {
            self.step = Step::Prepare;
            Effect::Engine(Command::Prepare { ticket, target })
        }
    }

    fn save(&mut self, values: Option<Values>) -> Effect {
        let Intent::Save {
            account,
            vault,
            username,
        } = &mut self.intent
        else {
            return Effect::Failed(CHANGED);
        };
        let (username, password, generated) = if let Some(mut typed) = values {
            let Some((role, secret)) = typed.pop() else {
                return Effect::Failed(CHANGED);
            };
            if typed.len() != 1
                || typed[0].0 != Role::Username
                || !self.target.roles().contains(&role)
                || !matches!(role, Role::CurrentPassword | Role::NewPassword)
            {
                return Effect::Failed(CHANGED);
            }
            let Ok(name) = std::str::from_utf8(typed[0].1.expose()) else {
                return Effect::Failed(CHANGED);
            };
            let Ok(value) = connector::Secret::new(secret.expose().to_vec()) else {
                return Effect::Failed("Enter a password first.");
            };
            (name.to_owned(), value, None)
        } else {
            let Some(secret) = fields::generate(&self.target) else {
                return Effect::Failed("This site’s password requirements aren’t supported.");
            };
            let Ok(copy) = connector::Secret::new(secret.expose().to_vec()) else {
                return Effect::Failed(CHANGED);
            };
            (username.take().unwrap_or_default(), copy, Some(secret))
        };
        if username.is_empty()
            || username.len() > 4096
            || username.chars().any(mellow_address::unsafe_text)
        {
            return Effect::Failed("Enter a username first.");
        }
        let url = self.target.document.origin.clone();
        self.step = Step::Write(generated);
        Effect::Helper(
            *account,
            Request::Save {
                vault: vault.id.clone(),
                title: url.trim_start_matches("https://").into(),
                url,
                username,
                password,
            },
        )
    }

    pub fn engine(&mut self, event: Event, list: &List) -> Effect {
        let id = self.ticket;
        match event {
            Event::Prepared { ticket, target }
                if ticket == id && matches!(self.step, Step::Prepare) =>
            {
                if self.target != target {
                    return Effect::Failed(CHANGED);
                }
                match &self.intent {
                    Intent::Fill { row, once } => {
                        let Some(login) = list.rows.iter().find(|r| r.id == *row) else {
                            return Effect::Failed(CHANGED);
                        };
                        let Some(roles) = target
                            .roles()
                            .into_iter()
                            .map(fields::lookup)
                            .collect::<Option<Vec<_>>>()
                        else {
                            return Effect::Failed(CHANGED);
                        };
                        let Some(dest) = policy::destination(&target.document.origin) else {
                            return Effect::Failed(CHANGED);
                        };
                        let sites = &login.candidate.sites;
                        let valid = match once {
                            Some(saved) => {
                                target.document.top_level()
                                    && list.query.is_some()
                                    && policy::manual_origin(sites, &dest).as_ref() == Some(saved)
                            }
                            None => sites.iter().any(|s| policy::matches(s, &dest)),
                        };
                        if !valid {
                            return Effect::Failed(CHANGED);
                        }
                        self.step = Step::Get;
                        Effect::Helper(
                            login.account,
                            Request::Get {
                                item: login.candidate.reference.clone(),
                                url: dest.origin,
                                roles,
                                fill_once: once.clone(),
                            },
                        )
                    }
                    Intent::Save { .. } if self.mode == Mode::Suggest => self.save(None),
                    _ => Effect::Failed(CHANGED),
                }
            }
            Event::Submitted { ticket, source }
                if ticket == id && matches!(self.step, Step::Capture) =>
            {
                if source != self.target || !source.save_source() {
                    return Effect::Failed(CHANGED);
                }
                self.step = Step::Take;
                Effect::Engine(Command::Take { ticket })
            }
            Event::Values { ticket, values } if ticket == id && matches!(self.step, Step::Take) => {
                self.save(Some(values))
            }
            // The login already exists in the vault when a fill ends. Every
            // ending names the vault, and none of them saves again.
            Event::Filled { ticket, roles } if ticket == id && matches!(self.step, Step::Fill) => {
                self.step = Step::End;
                let complete = self.target.roles() == roles;
                match &self.intent {
                    Intent::Save { vault, .. } if complete => {
                        Effect::Finished(format!("Saved in {} and filled", label(&vault.label)))
                    }
                    Intent::Save { vault, .. } => Effect::Finished(saved(&vault.label, PARTIAL)),
                    _ if complete => Effect::Finished("Filled".into()),
                    _ => Effect::Failed(PARTIAL),
                }
            }
            Event::Refused { ticket, reason } if ticket == id => {
                let partial = reason == forms::Reason::Partial;
                if matches!(self.step, Step::Fill)
                    && let Intent::Save { vault, .. } = &self.intent
                {
                    let message = saved(&vault.label, if partial { PARTIAL } else { UNFILLED });
                    self.step = Step::End;
                    Effect::Finished(message)
                } else if partial {
                    Effect::Failed(PARTIAL)
                } else {
                    Effect::Failed(CHANGED)
                }
            }
            _ => Effect::Wait,
        }
    }

    pub fn helper(&mut self, reply: Result<Reply, connector::Error>) -> Effect {
        let step = std::mem::replace(&mut self.step, Step::End);
        let roles = self.target.roles();
        let values = match (step, reply) {
            (Step::Get, Ok(Reply::Values(values))) if values.len() == roles.len() => {
                let mut out = vec![];
                for ((from, value), to) in values.into_iter().zip(roles) {
                    if fields::lookup(to) != Some(from) {
                        return Effect::Failed(CHANGED);
                    }
                    let Ok(secret) = forms::Secret::new(value.expose().to_vec()) else {
                        return Effect::Failed(CHANGED);
                    };
                    out.push((to, secret));
                }
                out
            }
            (Step::Write(generated), Ok(Reply::Saved(item))) => {
                let Intent::Save { vault, .. } = &self.intent else {
                    return Effect::Failed(UNKNOWN);
                };
                if item.vault != vault.id {
                    return Effect::Failed(UNKNOWN);
                }
                let Some(generated) = generated else {
                    return Effect::Finished(format!("Saved in {}", label(&vault.label)));
                };
                let mut out = vec![];
                for role in roles {
                    let Ok(value) = forms::Secret::new(generated.expose().to_vec()) else {
                        return Effect::Failed(CHANGED);
                    };
                    out.push((role, value));
                }
                out
            }
            (
                Step::Write(_),
                Err(connector::Error::Denied | connector::Error::Invalid | connector::Error::Stale),
            ) => {
                return Effect::Failed(
                    "1Password couldn’t save this login. Check that you can save items in this vault.",
                );
            }
            (Step::Write(_), _) => return Effect::Failed(UNKNOWN),
            (Step::Get, Err(connector::Error::Unavailable)) if self.mode == Mode::Code => {
                return Effect::Failed(
                    "1Password couldn’t provide a one-time code. Check that this login has a code in 1Password.",
                );
            }
            (_, Err(error)) => return Effect::Failed(list::problem(error)),
            _ => return Effect::Failed(CHANGED),
        };
        self.step = Step::Fill;
        Effect::Engine(Command::Fill {
            ticket: self.ticket,
            target: self.target.clone(),
            values,
        })
    }
}
