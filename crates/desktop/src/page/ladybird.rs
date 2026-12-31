//! A disposable Ladybird view, opened only from the engine menu. It is not
//! an Adapter, so no preference, comparison or fallback can ever choose it.
use super::*;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

const ENGINE: &str = "Ladybird";

/// The build and the environment must both opt in. A helper that happens to
/// be installed is never looked up.
pub fn configured() -> Option<PathBuf> {
    if !cfg!(all(
        feature = "windows-ladybird",
        any(windows, target_os = "linux")
    )) {
        return None;
    }
    requested(std::env::var_os("MELLOW_LADYBIRD_BROWSER"))
}

fn requested(value: Option<OsString>) -> Option<PathBuf> {
    value.filter(|path| !path.is_empty()).map(PathBuf::from)
}

fn open(helper: Option<&Path>, url: &str, size: Size) -> anyhow::Result<Box<dyn Host>> {
    let helper = helper
        .filter(|path| path.is_absolute())
        .ok_or_else(|| anyhow::anyhow!("The Ladybird helper needs an absolute path."))?;
    anyhow::ensure!(helper.is_file(), "The Ladybird helper is missing.");
    launch(helper, url, size)
}

#[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
fn launch(helper: &Path, url: &str, size: Size) -> anyhow::Result<Box<dyn Host>> {
    mellow_host::browse_ladybird(helper, url, size)
}

#[cfg(not(all(feature = "windows-ladybird", any(windows, target_os = "linux"))))]
fn launch(_: &Path, _: &str, _: Size) -> anyhow::Result<Box<dyn Host>> {
    anyhow::bail!("This build can’t open Ladybird.")
}

impl Page {
    /// Takes no engine preference and no site data. A helper that can't
    /// start leaves its error in the pane and never opens another engine.
    pub fn ladybird(
        dest: mellow_address::Destination,
        helper: Option<&Path>,
        bounds: Bounds<Pixels>,
        scale: f32,
    ) -> Self {
        let size = viewport(bounds).scaled(scale);
        let result = open(helper, &dest.url, size).map_err(|error| error.to_string());
        Self::assemble(
            Document::preview(dest),
            ENGINE,
            false,
            bounds,
            size,
            result,
            #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
            None,
        )
    }

    /// The address of a visible tab after its engine confirmed a plain GET.
    /// A page still on its way, a submitted form and a recovered copy have none.
    pub fn settled_address(&self) -> Option<&str> {
        (self.accepts_page_request()
            && !self.loading
            && !self.document.private_result
            && !self.document.address_unsaved()
            && self.held.events.is_empty()
            && self.replacement.is_none()
            && self.attachment.is_none())
        .then_some(self.document.url.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDRESS: &str = "https://example.test/trail";

    struct Idle;

    impl Host for Idle {
        fn send(&mut self, _: Input) {}
        fn take_frame(&self) -> Option<mellow_host::Frame> {
            None
        }
        fn error(&self) -> Option<String> {
            None
        }
        fn frozen(&self) -> bool {
            false
        }
        fn freeze(&self, _: bool) {}
        fn stop(&self) {}
    }

    fn live(document: Document) -> Page {
        Page::assemble(
            document,
            "Chromium",
            false,
            Bounds::default(),
            Size::new(800, 600),
            Ok(Box::new(Idle)),
            #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
            None,
        )
    }

    #[test]
    fn only_an_explicit_path_selects_a_helper() {
        assert_eq!(requested(None), None);
        assert_eq!(requested(Some("".into())), None);
        assert_eq!(
            requested(Some("helper".into())),
            Some(PathBuf::from("helper"))
        );
        if !cfg!(feature = "windows-ladybird") {
            assert_eq!(configured(), None);
        }
    }

    #[test]
    fn a_helper_that_cannot_start_never_becomes_another_engine() {
        let home = tempfile::tempdir().unwrap();
        let missing = home.path().join("mellow-ladybird-browser");
        for (helper, reason) in [
            (None, "The Ladybird helper needs an absolute path."),
            (
                Some(Path::new("mellow-ladybird-browser")),
                "The Ladybird helper needs an absolute path.",
            ),
            (Some(missing.as_path()), "The Ladybird helper is missing."),
            // A directory isn't a program either.
            (Some(home.path()), "The Ladybird helper is missing."),
        ] {
            let dest = mellow_address::page(ADDRESS).unwrap();
            let page = Page::ladybird(dest, helper, Bounds::default(), 1.);
            assert!(page.crashed());
            assert_eq!(page.engine, "Ladybird");
            assert_eq!(page.failure.as_deref(), Some(reason));
            assert_eq!(page.document.url, ADDRESS);
            // Nothing ties the pane to a tab, and Keep has no address.
            assert!(page.document.detached());
            assert_eq!(page.document.navigation_id(), None);
            assert_eq!(page.detached_address(), None);
        }
    }

    #[test]
    fn the_engine_is_never_a_preference_or_a_fallback() {
        let installed = Adapters::installed();
        assert!(!installed.supports(ENGINE));
        assert_ne!(installed.resolve(ENGINE), ENGINE);
        assert_eq!(installed.resolve_live(ENGINE, "Gecko"), "Gecko");
        assert_eq!(
            describe_failure(ENGINE, -105),
            "Ladybird couldn’t load this page. Check the address and your connection."
        );
    }

    #[test]
    fn only_a_visible_committed_get_offers_its_address() {
        let home = tempfile::tempdir().unwrap();
        let core = Session::desktop(home.path(), None).unwrap();
        let visit = core.open_url(String::new(), ADDRESS.into()).unwrap();
        let mut page = live(Document::new(visit, String::new()));
        page.loading = false;
        // The row has this address, but no engine has confirmed it.
        assert_eq!(page.settled_address(), None);
        page.document.committed(&core, ADDRESS.into(), true);
        assert_eq!(page.settled_address(), Some(ADDRESS));

        page.loading = true;
        assert_eq!(page.settled_address(), None);
        page.loading = false;
        page.failure = Some("Failed".into());
        assert_eq!(page.settled_address(), None);
        page.failure = None;
        page.visible = false;
        assert_eq!(page.settled_address(), None);
        page.visible = true;
        assert_eq!(page.settled_address(), Some(ADDRESS));

        page.document.committed(&core, ADDRESS.into(), false);
        assert_eq!(page.settled_address(), None);
        page.document.committed(&core, ADDRESS.into(), true);
        page.document.detach();
        assert_eq!(page.settled_address(), None);
    }

    #[test]
    fn a_preview_never_offers_its_address_to_ladybird() {
        let home = tempfile::tempdir().unwrap();
        let core = Session::desktop(home.path(), None).unwrap();
        let dest = mellow_address::page(ADDRESS).unwrap();
        let mut page = live(Document::preview(dest));
        page.loading = false;
        page.document.committed(&core, ADDRESS.into(), true);
        assert_eq!(page.settled_address(), None);
    }
}
