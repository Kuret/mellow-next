//! One light or dark preference for every engine in this process. The shell
//! reports what the operating system uses. Each helper starts with the
//! current value and hears about every later change.
use mellow_surface::{COLOR_SCHEME, ColorScheme};
use std::{
    process::Command,
    sync::{Mutex, OnceLock, mpsc::SyncSender},
};

struct Shared {
    current: ColorScheme,
    next: u64,
    helpers: Vec<(u64, SyncSender<()>)>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    current: ColorScheme::Light,
    next: 0,
    helpers: Vec::new(),
});

/// The value of MELLOW_COLOR_SCHEME, which wins over the system's.
pub fn forced_color_scheme() -> Option<ColorScheme> {
    static FORCED: OnceLock<Option<ColorScheme>> = OnceLock::new();
    *FORCED.get_or_init(ColorScheme::from_env)
}

/// The value pages see: MELLOW_COLOR_SCHEME, or else the system's.
pub fn color_scheme() -> ColorScheme {
    forced_color_scheme().unwrap_or_else(|| SHARED.lock().unwrap().current)
}

/// Report the operating system's preference, never the look of the sidebar.
/// Cheap to repeat with an unchanged value.
pub fn set_color_scheme(scheme: ColorScheme) {
    let mut shared = SHARED.lock().unwrap();
    if std::mem::replace(&mut shared.current, scheme) != scheme && forced_color_scheme().is_none() {
        // A full channel already holds a wakeup that the helper's writer
        // has yet to see. It reads the current value after that.
        for (_, wake) in &shared.helpers {
            let _ = wake.try_send(());
        }
    }
}

pub(crate) fn configure(child: &mut Command) {
    child.env(COLOR_SCHEME, color_scheme().name());
}

/// What one helper process was last told.
#[derive(Default)]
pub(crate) struct Follower(Mutex<Option<Told>>);

struct Told {
    id: u64,
    scheme: ColorScheme,
}

impl Follower {
    /// Call before building the helper's environment. A change during startup
    /// can then reach the helper twice, but never get lost.
    pub fn start(&self, wake: &SyncSender<()>) {
        let scheme = color_scheme();
        let mut told = self.0.lock().unwrap();
        debug_assert!(told.is_none());
        let mut shared = SHARED.lock().unwrap();
        let id = shared.next;
        shared.next += 1;
        shared.helpers.push((id, wake.clone()));
        *told = Some(Told { id, scheme });
    }

    pub fn change(&self) -> Option<ColorScheme> {
        let mut told = self.0.lock().unwrap();
        let told = told.as_mut()?;
        let scheme = color_scheme();
        (std::mem::replace(&mut told.scheme, scheme) != scheme).then_some(scheme)
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        if let Some(told) = self.0.get_mut().unwrap().take() {
            let mut shared = SHARED.lock().unwrap();
            shared.helpers.retain(|(id, _)| *id != told.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;

    #[test]
    fn a_change_wakes_each_helper_once_and_only_while_it_runs() {
        if forced_color_scheme().is_some() {
            return;
        }
        set_color_scheme(ColorScheme::Light);
        let (wake, woken) = sync_channel(1);
        let helper = Follower::default();
        assert_eq!(helper.change(), None);
        helper.start(&wake);
        set_color_scheme(ColorScheme::Light);
        assert!(woken.try_recv().is_err());
        assert_eq!(helper.change(), None);
        set_color_scheme(ColorScheme::Dark);
        assert!(woken.try_recv().is_ok());
        assert_eq!(helper.change(), Some(ColorScheme::Dark));
        assert_eq!(helper.change(), None);
        // Only the latest value matters to a helper that was busy.
        set_color_scheme(ColorScheme::Light);
        set_color_scheme(ColorScheme::Dark);
        assert_eq!(helper.change(), None);
        while woken.try_recv().is_ok() {}
        drop(helper);
        set_color_scheme(ColorScheme::Light);
        assert!(woken.try_recv().is_err());
    }
}
