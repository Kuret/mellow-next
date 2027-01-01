//! Native sign-in uses a separate host channel. A LoginTarget only identifies
//! the displayed document. It never authorizes a field or a credential.
use super::{LoginTarget, Page};
use mellow_host::forms::{Command, Event};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn private_sign_in_requires_tls_and_the_original_document() {
        let context = Arc::new(());
        let target = LoginTarget::new(&context, "https://shop.test:8443".into());
        assert!(target.secure_document(&context, "https://shop.test:8443"));
        assert!(!target.secure_document(&context, "https://shop.test"));
        assert!(!target.secure_document(&Arc::new(()), "https://shop.test:8443"));
        let local = LoginTarget::new(&context, "http://localhost".into());
        assert!(!local.secure_document(&context, "http://localhost"));
    }
}

impl LoginTarget {
    fn secure_document(&self, context: &std::sync::Arc<()>, origin: &str) -> bool {
        origin.starts_with("https://") && self.matches(context, origin)
    }
}

impl Page {
    pub fn submission_document(&self) -> std::sync::Weak<()> {
        std::sync::Arc::downgrade(&self.submission_document)
    }

    pub fn supports_login_panel(&self) -> bool {
        self.engine != "Ladybird" || self.host.as_ref().is_some_and(|host| host.ladybird_fill())
    }

    /// A page that a form submission led to counts too. The step after a
    /// sign-in, such as a one-time code, is usually one. Its address stays
    /// out of sync and history, but it is the committed HTTPS document, and
    /// the adapter checks that origin again before every read or write.
    pub fn password_target(&self) -> Option<LoginTarget> {
        if self.fullscreen.is_some()
            || self.capture.is_some()
            || self.held.between
            || !self.held.events.is_empty()
        {
            return None;
        }
        let origin = self.review_origin()?;
        origin
            .starts_with("https://")
            .then(|| LoginTarget::new(&self.context, origin))
    }

    pub fn accepts_passwords(&self, target: &LoginTarget) -> bool {
        self.password_target()
            .is_some_and(|current| target.secure_document(&self.context, &current.origin))
    }

    pub fn send_form(&self, target: &LoginTarget, command: Command) -> bool {
        self.focused == Some(true) && self.accepts_passwords(target) && self.post_form(command)
    }

    fn post_form(&self, command: Command) -> bool {
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        if let Some(tab) = self.native.as_ref() {
            return tab.forms(command);
        }
        self.host.as_ref().is_some_and(|host| host.forms(command))
    }

    // Cancellation must still reach a view after focus or the document changed.
    pub fn stop_forms(&self, generation: u64) {
        self.post_form(Command::Watch {
            forms: false,
            submits: false,
            generation,
        });
        drop(self.form_events());
    }

    pub fn form_events(&self) -> Vec<Event> {
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        if let Some(tab) = self.native.as_ref() {
            return tab.form_events();
        }
        self.host
            .as_ref()
            .map_or_else(Vec::new, |host| host.form_events())
    }
}
