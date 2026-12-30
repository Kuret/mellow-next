//! A pending main-frame request is distinct from the committed document.
//! The History API and fragments do not make a new GET request.
use cef::TransitionType;

#[derive(Default)]
pub(super) struct History {
    pub current: Option<usize>,
    pub stamps: Vec<i64>,
    pub has_post: bool,
}

struct Request {
    url: String,
    form: bool,
}

#[derive(Default)]
pub(super) struct Navigation {
    pending: Option<Request>,
    load: Option<TransitionType>,
    committed: bool,
    // Returning from the back/forward cache can skip OnBeforeBrowse. A
    // separate GET to the very same URL must never authorize an older visit.
    history: Vec<(i64, Option<String>)>,
}

fn form(transition: TransitionType) -> bool {
    transition.get_raw() & TransitionType::SOURCE_MASK.get_raw()
        == TransitionType::FORM_SUBMIT.get_raw()
}

fn without_fragment(url: &str) -> &str {
    url.split_once('#').map_or(url, |(address, _)| address)
}

impl Navigation {
    pub fn request(&mut self, url: String, get: bool, redirect: bool, transition: TransitionType) {
        let form = form(transition);
        // A 303 after a POST is a GET with no body. Require the initial
        // request too. CEF has no request ID here, so fail closed for an
        // ambiguous redirected form even if another GET has started.
        let allowed =
            get && (!redirect || (!form && self.pending.as_ref().is_some_and(|p| !p.form)));
        self.pending = allowed.then_some(Request { url, form });
    }

    pub fn load_start(&mut self, transition: TransitionType) {
        self.load = Some(transition);
    }

    fn restored(&self, url: &str, list: &History) -> bool {
        let Some(index) = list.current else {
            return false;
        };
        // Chromium updates the timestamp of the entry it restores. Every
        // *other* entry must still be in the same slot. Never guess after a
        // history reset, a trim, or a traversal we could not observe.
        self.history.len() == list.stamps.len()
            && self
                .history
                .get(index)
                .is_some_and(|(_, known)| known.as_deref() == Some(url))
            && self
                .history
                .iter()
                .zip(&list.stamps)
                .enumerate()
                .all(|(i, ((old, _), stamp))| i == index || (*stamp != 0 && stamp == old))
    }

    fn remember(&mut self, url: &str, list: &History) {
        let Some(index) = list.current.filter(|i| *i < list.stamps.len()) else {
            self.history.clear();
            return;
        };
        self.history
            .resize_with(list.stamps.len(), Default::default);
        for (i, ((old, shared), stamp)) in self.history.iter_mut().zip(&list.stamps).enumerate() {
            if i == index {
                *shared = self.committed.then(|| url.to_owned());
            } else if *stamp == 0 || stamp != old {
                *shared = None;
            }
            *old = *stamp;
        }
    }

    pub fn address(&mut self, url: &str, list: &History) -> (bool, bool) {
        let load = self.load.take();
        if let Some(transition) = load {
            let pending = self.pending.take();
            // A script can refresh a POST result after a redirect. The
            // refresh itself is a GET, not a separate visit to the URL.
            let reload = transition.get_raw() & TransitionType::SOURCE_MASK.get_raw()
                == TransitionType::RELOAD.get_raw();
            // Chromium reports location.reload() as a client redirect.
            let scripted =
                transition.get_raw() & TransitionType::CLIENT_REDIRECT_FLAG.get_raw() != 0;
            self.committed = !list.has_post
                && (!(reload || scripted) || self.committed)
                && if transition.get_raw() & TransitionType::FORWARD_BACK_FLAG.get_raw() != 0 {
                    self.restored(url, list)
                } else {
                    pending.is_some_and(|p| {
                        p.form == form(transition)
                            && without_fragment(&p.url) == without_fragment(url)
                    })
                };
        }
        self.remember(url, list);
        (self.committed, load.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TransitionType as T;

    fn at(index: usize, stamps: &[i64]) -> History {
        History {
            current: Some(index),
            stamps: stamps.to_vec(),
            has_post: false,
        }
    }

    fn visit(nav: &mut Navigation, url: &str, history: &History) {
        nav.request(url.into(), true, false, T::LINK);
        nav.load_start(T::LINK);
        assert_eq!(nav.address(url, history), (true, false));
    }

    #[test]
    fn history_uses_the_committed_method_until_a_new_document_arrives() {
        let mut nav = Navigation::default();
        visit(&mut nav, "/start", &at(0, &[1]));
        nav.request("/submit".into(), false, false, T::FORM_SUBMIT);
        assert_eq!(nav.address("/still-editing", &at(1, &[1, 2])), (true, true));
        nav.request("/receipt".into(), true, true, T::FORM_SUBMIT);
        nav.load_start(T::FORM_SUBMIT);
        assert_eq!(nav.address("/receipt", &at(2, &[1, 2, 3])), (false, false));
        nav.request("/new".into(), true, false, T::LINK);
        assert_eq!(
            nav.address("/receipt#id", &at(3, &[1, 2, 3, 4])),
            (false, true)
        );
        nav.load_start(T::LINK);
        assert_eq!(nav.address("/new", &at(4, &[1, 2, 3, 4, 5])), (true, false));
        for (index, url, share) in [
            (0, "/start", true),
            (2, "/receipt", false),
            (3, "/receipt#id", false),
            (4, "/new", true),
        ] {
            nav.load_start(T::FORWARD_BACK_FLAG);
            assert_eq!(
                nav.address(url, &at(index, &[1, 2, 3, 4, 5])),
                (share, false)
            );
        }
    }

    #[test]
    fn two_visits_to_one_address_keep_separate_permissions() {
        let mut nav = Navigation::default();
        nav.request("/submit".into(), false, false, T::FORM_SUBMIT);
        nav.request("/receipt".into(), true, true, T::FORM_SUBMIT);
        nav.load_start(T::FORM_SUBMIT);
        assert_eq!(nav.address("/receipt", &at(0, &[1])), (false, false));
        assert_eq!(nav.address("/review", &at(1, &[1, 2])), (false, true));
        visit(&mut nav, "/next", &at(2, &[1, 2, 3]));
        visit(&mut nav, "/review", &at(3, &[1, 2, 3, 4]));
        // A network request during traversal cannot override the old entry.
        nav.request("/review".into(), true, false, T::FORWARD_BACK_FLAG);
        nav.load_start(T::FORWARD_BACK_FLAG);
        assert_eq!(
            nav.address("/review", &at(1, &[1, 5, 3, 4])),
            (false, false)
        );
        assert_eq!(nav.address("/step", &at(1, &[1, 6, 3, 4])), (false, true));
        nav.load_start(T::FORWARD_BACK_FLAG);
        assert_eq!(nav.address("/review", &at(3, &[1, 6, 3, 7])), (true, false));
    }

    #[test]
    fn missing_or_shifted_history_cannot_grant_access() {
        for list in [
            at(0, &[3, 4]),
            at(0, &[3, 2, 4]),
            at(0, &[3, 0]),
            History::default(),
            History {
                has_post: true,
                ..at(0, &[3, 2])
            },
        ] {
            let mut nav = Navigation::default();
            visit(&mut nav, "/a", &at(0, &[1]));
            visit(&mut nav, "/b", &at(1, &[1, 2]));
            nav.load_start(T::FORWARD_BACK_FLAG);
            assert_eq!(nav.address("/a", &list), (false, false));
        }
    }

    #[test]
    fn refresh_inherits_the_previous_decision() {
        for share in [false, true] {
            let mut nav = Navigation::default();
            nav.request("/receipt".into(), share, false, T::LINK);
            nav.load_start(T::LINK);
            assert_eq!(nav.address("/receipt", &at(0, &[1])), (share, false));
            for kind in [T::RELOAD, T::CLIENT_REDIRECT_FLAG] {
                nav.request("/receipt".into(), true, false, kind);
                nav.load_start(kind);
                assert_eq!(nav.address("/receipt", &at(0, &[2])), (share, false));
            }
            assert_eq!(nav.address("/review", &at(1, &[2, 3])), (share, true));
            visit(&mut nav, "/next", &at(2, &[2, 3, 4]));
        }
    }

    #[test]
    fn another_get_cannot_authorize_a_redirected_form() {
        let mut nav = Navigation::default();
        nav.request("/order".into(), false, false, T::FORM_SUBMIT);
        nav.request("/other".into(), true, false, T::LINK);
        nav.request("/receipt".into(), true, true, T::FORM_SUBMIT);
        nav.load_start(T::FORM_SUBMIT);
        assert_eq!(nav.address("/receipt", &at(0, &[1])), (false, false));
        nav.request("/other".into(), true, false, T::LINK);
        nav.load_start(T::LINK);
        assert_eq!(nav.address("/receipt", &at(0, &[2])), (false, false));
        nav.request("/go".into(), true, false, T::LINK);
        nav.request("/landing".into(), true, true, T::LINK);
        nav.load_start(T::LINK);
        assert_eq!(nav.address("/landing#here", &at(1, &[2, 3])), (true, false));
    }
}
