//! WebKitGTK evaluates host scripts with a forced user gesture and removes
//! transient activation afterwards. For bookkeeping use replies to a fixed
//! isolated script instead. Keep at most one waiting reply for the live page.
use super::{Navigation, Output, status, title};
use crate::page::WORLD;
use anyhow::{Result, ensure};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use webkit6::{
    ScriptMessageReply, UserContentInjectedFrames, UserContentManager, UserScript,
    UserScriptInjectionTime, WebView,
    javascriptcore::{Context, Value},
    prelude::*,
};

#[derive(Default)]
pub(super) struct Bridge {
    ready: Option<(ScriptMessageReply, Context)>,
    address: bool,
    exit: bool,
}

impl Bridge {
    pub(super) fn exit(&mut self) {
        self.exit = true;
        self.send();
    }

    pub(super) fn address(&mut self) {
        self.address = true;
        self.send();
    }

    fn send(&mut self) {
        if self.ready.is_none() {
            return;
        }
        let command = if std::mem::take(&mut self.exit) {
            "exit"
        } else if std::mem::take(&mut self.address) {
            "address"
        } else {
            return;
        };
        if let Some((reply, context)) = self.ready.take() {
            reply.return_value(&Value::new_string(&context, Some(command)));
        }
    }
}

pub(super) fn install(
    web: &WebView,
    manager: &UserContentManager,
    state: Rc<RefCell<Navigation>>,
    shield: Rc<Cell<bool>>,
    out: Output,
) -> Result<()> {
    manager.add_script(&UserScript::for_world(
        include_str!("bridge.js"),
        UserContentInjectedFrames::TopFrame,
        UserScriptInjectionTime::Start,
        WORLD,
        &[],
        &[],
    ));
    let target = web.downgrade();
    manager.connect_script_message_with_reply_received(Some("page"), move |_, value, reply| {
        if value.is_string()
            && let Some(web) = target.upgrade()
            && let Some(context) = value.context()
            && let Some((tag, body)) = value.to_str().split_once('\n')
        {
            let mut nav = state.borrow_mut();
            if tag == "open" {
                if !nav.pending
                    && let Some(url) = mellow_address::parse_web(&nav.address)
                    && url.origin().ascii_serialization() == body
                {
                    let css = if shield.get() {
                        mellow_blocking::cosmetic_stylesheet(&nav.address).unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let hello = format!("{}\n{css}", nav.generation);
                    reply.return_value(&Value::new_string(&context, Some(&hello)));
                }
            } else if let Ok(generation) = tag.parse::<u64>()
                && generation == nav.generation
            {
                if web.uri().as_deref() == Some(body)
                    && let Some(event) = nav.same(generation, body)
                {
                    nav.remember(web.back_forward_list().and_then(|list| list.current_item()));
                    out.send(event);
                    title(&web, &nav, out);
                    status(&web, out);
                }
                nav.bridge.ready = Some((reply.clone(), context));
                nav.bridge.send();
            }
        }
        true
    });
    ensure!(
        manager.register_script_message_handler_with_reply("page", Some(WORLD)),
        "WebKit could not connect to the page."
    );
    Ok(())
}
