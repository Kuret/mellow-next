//! Attach a versioned WebKit request list before the first navigation.
//! Completion handlers own no view. Dropping a pending pane cannot start a load.
use block2::RcBlock;
use objc2::rc::Retained;
use objc2_foundation::{MainThreadMarker, NSError, NSString};
use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore};
use std::{
    cell::OnceCell,
    rc::Rc,
    sync::mpsc::{self, TryRecvError},
    time::{Duration, Instant},
};

type List = Retained<WKContentRuleList>;
type Pending = Rc<OnceCell<Option<List>>>;

pub(super) struct Rules {
    store: Retained<WKContentRuleListStore>,
    name: Retained<NSString>,
    step: Step,
    started: Instant,
}

enum Step {
    Checking(Pending),
    Reading(mpsc::Receiver<Option<String>>),
    Compiling(Pending),
}

impl Rules {
    pub(super) fn start(mtm: MainThreadMarker) -> Option<Self> {
        // SAFETY: WebKit invokes this API and both completion handlers on
        // the application thread. The identifier contains only a fixed
        // prefix and the digest of the shipped content rules.
        let store = unsafe { WKContentRuleListStore::defaultStore(mtm)? };
        let name = NSString::from_str(&format!("mellow-{}", mellow_blocking::WEBKIT_FILTER_ID));
        let result = Pending::default();
        unsafe {
            store.lookUpContentRuleListForIdentifier_completionHandler(
                Some(&name),
                Some(&reply(result.clone())),
            );
        }
        Some(Self {
            store,
            name,
            step: Step::Checking(result),
            started: Instant::now(),
        })
    }

    pub(super) fn ready(&mut self) -> Result<Option<List>, ()> {
        // The first compilation can take longer than a frame timeout.
        // Bound both the lookup and compilation and fail before loading.
        if self.started.elapsed() > Duration::from_secs(25) {
            return Err(());
        }
        match &self.step {
            Step::Checking(slot) => match slot.get() {
                Some(Some(list)) => return Ok(Some(list.clone())),
                None => (),
                Some(None) => {
                    let (tx, rx) = mpsc::sync_channel(1);
                    std::thread::Builder::new()
                        .name("webkit-rules".into())
                        .spawn(move || {
                            let data = mellow_blocking::webkit_rules()
                                .ok()
                                .and_then(|b| String::from_utf8(b).ok());
                            let _ = tx.send(data);
                        })
                        .map_err(|_| ())?;
                    self.step = Step::Reading(rx);
                }
            },
            Step::Reading(rx) => match rx.try_recv() {
                Ok(Some(rules)) => {
                    let result = Pending::default();
                    // SAFETY: The bundled list is valid UTF-8. WebKit copies
                    // the data and reply before the call returns.
                    unsafe {
                        self.store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                            Some(&self.name), Some(&NSString::from_str(&rules)), Some(&reply(result.clone())),
                        );
                    }
                    self.step = Step::Compiling(result);
                }
                Ok(None) | Err(TryRecvError::Disconnected) => return Err(()),
                Err(TryRecvError::Empty) => (),
            },
            Step::Compiling(slot) => match slot.get() {
                Some(Some(list)) => return Ok(Some(list.clone())),
                Some(None) => return Err(()),
                None => (),
            },
        }
        Ok(None)
    }
}

fn reply(slot: Pending) -> RcBlock<dyn Fn(*mut WKContentRuleList, *mut NSError)> {
    RcBlock::new(move |list: *mut WKContentRuleList, error: *mut NSError| {
        // SAFETY: WebKit lends an optional valid rule list to this block.
        let value = if error.is_null() {
            unsafe { Retained::retain(list) }
        } else {
            None
        };
        let _ = slot.set(value);
    })
}
