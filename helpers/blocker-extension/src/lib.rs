//! Single-threaded adapter. JS copies a base directly into the Vec that Base
//! will own. Small calls reuse one buffer. No raw Rust handles cross the ABI.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use mellow_blocking::{Base, Kind, Library, Overlay, Policy, Query, Verdict, page_scripts};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{cell::RefCell, collections::HashMap, sync::Arc};

#[derive(Deserialize)]
struct Request<'a> {
    url: &'a str,
    top: &'a str,
    source: &'a str,
    kind: Kind,
    method: &'a str,
}

pub fn decision(policy: &Policy, bytes: &[u8]) -> Option<Value> {
    let q: Request = serde_json::from_slice(bytes).ok()?;
    Some(
        match policy.check(&Query {
            url: q.url,
            source: q.source,
            top: q.top,
            kind: q.kind,
            method: q.method,
        }) {
            Verdict::Allow => json!("Allow"),
            Verdict::Block => json!("Block"),
            Verdict::Stop => json!("Stop"),
            Verdict::Rewrite(url) => json!({"redirectUrl":url}),
            Verdict::Replace { mime, body } => json!({
                "redirectUrl": format!("data:{mime};base64,{}", STANDARD.encode(body))
            }),
        },
    )
}

#[derive(Default)]
struct State {
    buffer: Vec<u8>,
    base: Option<Arc<Base>>,
    library: Option<Arc<Library>>,
    policies: HashMap<u32, Arc<Policy>>,
}

thread_local! { static STATE: RefCell<State> = RefCell::default(); }

#[unsafe(no_mangle)]
pub extern "C" fn reserve(len: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        s.buffer.resize(len, 0);
        s.buffer.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn library() -> bool {
    STATE.with_borrow_mut(|s| {
        s.library = Library::open(&s.buffer).ok();
        s.buffer = Vec::new();
        s.library.is_some()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn base() -> bool {
    STATE.with_borrow_mut(|s| {
        let mut bytes = std::mem::take(&mut s.buffer);
        if bytes.len() < 32 {
            return false;
        }
        let hash = bytes[bytes.len() - 32..].try_into().unwrap();
        bytes.truncate(bytes.len() - 32);
        s.base = Base::open(bytes, hash).ok();
        s.base.is_some()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn install(id: u32) -> bool {
    STATE.with_borrow_mut(|s| {
        let (Some(base), Some(library)) = (&s.base, &s.library) else {
            return false;
        };
        let Ok(overlay) = serde_json::from_slice::<Overlay>(&s.buffer) else {
            return false;
        };
        let Ok(policy) = Policy::new(base.clone(), library.clone(), &overlay) else {
            return false;
        };
        if !policy.self_check() {
            return false;
        }
        s.policies.insert(id, policy);
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn release(id: u32) {
    STATE.with_borrow_mut(|s| {
        s.policies.remove(&id);
    });
}

#[derive(Deserialize)]
struct Frame {
    url: String,
    top: String,
    #[serde(default)]
    classes: Vec<String>,
    #[serde(default)]
    ids: Vec<String>,
}

fn run(policy: &Policy, op: u32, input: &[u8]) -> Option<Value> {
    match op {
        0 => decision(policy, input),
        1 => Some(json!(policy.active(std::str::from_utf8(input).ok()?))),
        2 | 3 => {
            let frame: Frame = serde_json::from_slice(input).ok()?;
            let mut doc = policy.document(&frame.url, &frame.top);
            if op == 3 {
                let classes = frame.classes.iter().map(String::as_str).collect::<Vec<_>>();
                let ids = frame.ids.iter().map(String::as_str).collect::<Vec<_>>();
                return Some(json!(policy.selectors(&doc, &classes, &ids)));
            }
            // Gecko installs user sheets itself. Keep procedural and isolated
            // scriptlets in the shared isolated-world runner.
            let css = std::mem::take(&mut doc.css);
            let scripts = page_scripts(&frame.url, &doc);
            Some(
                json!({"css":css,"main":scripts.main,"isolated":scripts.isolated,
                         "generic":doc.generic,"csp":doc.csp}),
            )
        }
        _ => None,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn call(id: u32, op: u32) -> usize {
    STATE.with_borrow_mut(|s| {
        let Some(value) = s.policies.get(&id).and_then(|p| run(p, op, &s.buffer)) else {
            return 0;
        };
        s.buffer.clear();
        serde_json::to_writer(&mut s.buffer, &value).unwrap();
        s.buffer.len()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn output() -> *const u8 {
    STATE.with_borrow(|s| s.buffer.as_ptr())
}
