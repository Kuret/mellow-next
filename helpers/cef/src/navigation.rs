//! A pending main-frame request is distinct from the committed document.
//! The History API and fragments do not make a new GET request.
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Navigation {
    pending: Option<bool>,
    new_document: bool,
    committed: bool,
    // Returning from the back/forward cache can skip OnBeforeBrowse.
    public: VecDeque<String>,
}

impl Navigation {
    pub fn request(&mut self, get: bool, redirect: bool) {
        self.pending = Some(get && (!redirect || self.pending == Some(true)));
    }

    pub fn load_start(&mut self) {
        self.new_document = true;
    }

    pub fn address(&mut self, url: &str, no_post: Option<bool>) -> (bool, bool) {
        let fresh = std::mem::take(&mut self.new_document);
        let prior = self.public.iter().position(|v| v == url);
        if fresh {
            self.committed = match self.pending.take() {
                Some(share) => share && no_post != Some(false),
                None => no_post == Some(true) && prior.is_some(),
            };
        }
        if let Some(position) = prior {
            self.public.remove(position);
        }
        if self.committed {
            self.public.push_front(url.into());
            self.public.truncate(128);
        }
        (self.committed, !fresh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_uses_the_committed_method_until_a_new_document_arrives() {
        let mut nav = Navigation::default();
        nav.request(true, false);
        nav.load_start();
        assert_eq!(nav.address("/start", Some(true)), (true, false));
        nav.request(false, false);
        assert_eq!(nav.address("/still-editing", None), (true, true));
        nav.request(true, true);
        nav.load_start();
        assert_eq!(nav.address("/receipt", Some(true)), (false, false));
        nav.request(true, false);
        assert_eq!(nav.address("/receipt#id", Some(true)), (false, true));
        nav.load_start();
        assert_eq!(nav.address("/new", Some(true)), (true, false));
        for (url, no_post, share) in [
            ("/start", Some(true), true),
            ("/receipt", Some(true), false),
            ("/receipt#id", Some(true), false),
            ("/new", Some(false), false),
            ("/still-editing", None, false),
        ] {
            nav.load_start();
            assert_eq!(nav.address(url, no_post), (share, false));
        }
    }
}
