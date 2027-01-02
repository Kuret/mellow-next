use super::*;

impl Browser {
    pub(in crate::browser) fn login_header(&self) -> (String, String) {
        let Some(view) = &self.passwords.panel else {
            return ("1Password".into(), CHANGED.into());
        };
        let list = &view.list;
        let mut detail = vec![];
        let title = match &view.stage {
            Stage::Browse => {
                if let Some(vault) = &list.matching_vault {
                    detail.push(format!("Possible match · {}", label(vault)));
                } else if !view.hints.is_empty()
                    && list.rows.is_empty()
                    && !list.complete()
                    && list.query.is_none()
                {
                    detail.push("You may have saved logins for this site.".into());
                }
                if let Some((_, id, read)) = &list.reading {
                    let what = if matches!(read, Read::Names(_)) {
                        "Reading usernames in"
                    } else {
                        "Reading"
                    };
                    detail.push(format!("{what} {}…", list.account(*id).name));
                } else if let Some((id, _)) = list.queue.front() {
                    detail.push(format!("Reading {}…", list.account(*id).name));
                } else if view.offer.is_none() && list.complete() && list.rows.is_empty() {
                    detail.push(if list.query.is_some() {
                        "No logins found.".into()
                    } else {
                        format!("No logins for {}", view.dest.origin)
                    });
                }
                if list.accounts.len() > 1
                    && !list.busy()
                    && list.accounts.iter().all(|a| !a.opened)
                    && view.offer.is_none()
                {
                    detail.push("Choose an account to see its current logins. Mellow Next checks the live login before filling.".into());
                }
                if list.accounts.iter().any(|a| !a.opened) {
                    detail.push("Approving a request gives Mellow Next temporary access to your entire account. Check the app and account shown in the 1Password prompt.".into());
                }
                for account in &list.accounts {
                    if let Some(error) = account.problem {
                        detail.push(format!("{} · {error}", account.name));
                    } else if account.partial {
                        detail.push(format!(
                            "Some vaults in {} couldn’t be read. You may see fewer logins.",
                            account.name
                        ));
                    }
                }
                if view.offer.is_none()
                    && view.focused.is_none()
                    && list.accounts.iter().any(|a| a.opened)
                {
                    detail.push(NO_FIELD.into());
                }
                match view.fill_mode() {
                    Mode::Capture => "Save in 1Password",
                    Mode::Selected => "Fill the selected field",
                    Mode::Code => "Fill one-time code",
                    _ if list.query.is_some() => "Choose a login",
                    _ => "1Password · Logins",
                }
            }
            Stage::Once(id) => {
                if let Some(row) = list.rows.iter().find(|r| r.id == *id)
                    && let Some(origin) = &row.once
                {
                    detail.push(format!(
                        "{} is saved for {}. Fill it once on {}?",
                        label(&row.candidate.title),
                        label(origin),
                        label(&view.dest.origin)
                    ));
                }
                "Different website"
            }
            Stage::Vaults => "Save in 1Password",
            Stage::Review(id, index) => {
                let account = list.account(*id);
                if let Some(vault) = account.vaults.get(*index) {
                    detail.push(format!(
                        "Save this login for {} in {} / {}?",
                        label(&view.dest.origin),
                        account.name,
                        label(&vault.label)
                    ));
                }
                if let Some(username) = &view.username {
                    detail.push(format!("Username · {}", label(username)));
                    detail.push("Mellow Next saves the password before filling it in. If you don’t finish signing up, delete the login in 1Password.".into());
                }
                "Save as new"
            }
            Stage::Running(op) => {
                if matches!(op.intent, Intent::Save { .. }) {
                    "Saving…"
                } else {
                    "Filling…"
                }
            }
            Stage::Result(message) => {
                detail.push(message.clone());
                "1Password"
            }
        };
        (title.into(), detail.join("\n"))
    }

    pub(in crate::browser) fn login_items(&self) -> Vec<Entry> {
        let Some(view) = &self.passwords.panel else {
            return vec![];
        };
        let list = &view.list;
        let op = |action| Op::Password(view.screen, action);
        let mut rows = vec![
            Entry::new(
                "x",
                if matches!(view.stage, Stage::Result(_)) {
                    "Done"
                } else {
                    "Cancel"
                },
                op(Action::Cancel),
            )
            .hint("Esc"),
        ];
        match &view.stage {
            Stage::Once(id) => {
                rows.push(Entry::new("key-round", "Fill once", op(Action::Once(*id))))
            }
            Stage::Vaults => {
                for account in &list.accounts {
                    for (i, vault) in account.vaults.iter().enumerate() {
                        rows.push(
                            Entry::new(
                                "key-round",
                                label(&vault.label),
                                op(Action::Vault(account.id, i)),
                            )
                            .note(account.name.clone())
                            .spoken(),
                        );
                    }
                }
            }
            Stage::Review(..) => rows.push(Entry::new(
                "check",
                if view.mode == Mode::Suggest {
                    "Save and fill"
                } else {
                    "Save as new"
                },
                op(Action::Save),
            )),
            Stage::Running(_) => return rows,
            Stage::Result(_) => rows.push(Entry::new("rotate-cw", "Refresh", op(Action::Refresh))),
            Stage::Browse => {
                if view.offer.is_some() {
                    if !list.busy() {
                        for account in &list.accounts {
                            if !account.opened {
                                rows.push(Entry::new(
                                    "key-round",
                                    format!("Connect {}", account.name),
                                    op(Action::Connect(account.id)),
                                ));
                            } else {
                                for (i, vault) in account.vaults.iter().enumerate() {
                                    rows.push(
                                        Entry::new(
                                            "key-round",
                                            label(&vault.label),
                                            op(Action::Vault(account.id, i)),
                                        )
                                        .note(account.name.clone())
                                        .spoken(),
                                    );
                                }
                            }
                        }
                    }
                    return rows;
                }
                if view.mode != Mode::Login {
                    rows.push(Entry::new("arrow-left", "Back to logins", op(Action::Back)));
                }
                let code = view.fill_mode() == Mode::Code;
                for row in &list.rows {
                    let account = list.account(row.account);
                    let mut title = label(&row.candidate.title);
                    if self.passwords.continuation.as_ref().is_some_and(|c| {
                        c.tab == view.tab
                            && site(&view.dest) == c.site
                            && c.until > Instant::now()
                            && row.once.is_none()
                            && c.login == row.identity()
                    }) {
                        title = format!("Continue with {title}");
                    }
                    if code {
                        title = format!("Fill one-time code · {title}");
                    }
                    let name = row
                        .username
                        .as_deref()
                        .map(label)
                        .unwrap_or_else(|| "Username unavailable".into());
                    rows.push(
                        Entry::new("key-round", title, op(Action::Select(row.id)))
                            .note(format!(
                                "{name} · {} / {}",
                                account.name,
                                label(&row.candidate.vault_label)
                            ))
                            .spoken(),
                    );
                }
                if !list.busy() {
                    for account in &list.accounts {
                        if !account.opened {
                            let hints = view
                                .hints
                                .get(&account.id)
                                .filter(|_| list.query.is_none() && account.problem.is_none());
                            let connect = format!("Connect {}", account.name);
                            if let Some(names) =
                                hints.filter(|_| view.target(view.fill_mode()).is_some())
                            {
                                let verb = if code { "Fill one-time code" } else { "Fill" };
                                if names.is_empty() {
                                    rows.push(
                                        Entry::new(
                                            "key-round",
                                            format!("{verb} · {}", account.name),
                                            op(Action::QuickFill(account.id, None)),
                                        )
                                        .note("Choose a login if more than one matches this site")
                                        .spoken(),
                                    );
                                } else {
                                    for (index, name) in names.iter().enumerate() {
                                        rows.push(
                                            Entry::new(
                                                "key-round",
                                                format!("{verb} · {}", label(name)),
                                                op(Action::QuickFill(account.id, Some(index))),
                                            )
                                            .note(account.name.clone())
                                            .spoken(),
                                        );
                                    }
                                }
                            } else {
                                let row = Entry::new(
                                    "key-round",
                                    connect,
                                    op(Action::Connect(account.id)),
                                );
                                rows.push(if hints.is_some() {
                                    row.note("Possible match for this site").spoken()
                                } else {
                                    row
                                });
                            }
                        } else if let Some(cursor) = account.next {
                            rows.push(Entry::new(
                                "plus",
                                format!("More from {}", account.name),
                                op(Action::More(account.id, cursor)),
                            ));
                        }
                    }
                    if list.query.is_some() {
                        rows.push(Entry::new(
                            "arrow-left",
                            "Logins for this site",
                            op(Action::Matches),
                        ));
                    }
                }
                // Searching never waits for an account. It keeps its place in
                // the highlight while rows and other actions arrive around it.
                rows.push(Entry::new("search", "Choose a login…", op(Action::Search)).gap());
                if !list.busy() {
                    if view.mode == Mode::Login && view.target(Mode::Selected).is_some() {
                        rows.push(Entry::new(
                            "key-round",
                            "Fill the selected field",
                            op(Action::Selected),
                        ));
                    }
                    if list.accounts.iter().any(|a| !a.vaults.is_empty()) {
                        if view.target(Mode::Suggest).is_some() {
                            rows.push(Entry::new(
                                "key-round",
                                "Suggest a password",
                                op(Action::Suggest),
                            ));
                        }
                        if view.target(Mode::Capture).is_some() {
                            rows.push(Entry::new(
                                "plus",
                                "Save the login I typed",
                                op(Action::Capture),
                            ));
                        }
                    }
                    rows.push(Entry::new("rotate-cw", "Refresh", op(Action::Refresh)));
                }
            }
        }
        if matches!(view.stage, Stage::Browse | Stage::Result(_)) {
            if let Some(Panel::Passwords(target)) = self.manual_menu() {
                rows.push(Entry::new("key-round", "Start sign-in mode", Op::SignIn(target)).gap());
            }
            rows.push(Entry::new(
                "settings",
                "1Password settings",
                Op::Menu(Panel::PasswordSettings(Screen::Settings)),
            ));
        }
        rows
    }
}
