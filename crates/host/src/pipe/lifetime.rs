//! A tab can finish closing after its window disappears. Keep the process
//! alive until each renderer supervisor has dropped its temporary directory.
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

struct Workers {
    count: Mutex<usize>,
    idle: Condvar,
}
impl Workers {
    const fn new() -> Self {
        Self {
            count: Mutex::new(0),
            idle: Condvar::new(),
        }
    }
    fn register(&self) -> Guard<'_> {
        *self.count.lock().unwrap() += 1;
        Guard(self)
    }
    fn wait(&self, limit: Duration) -> bool {
        let (count, _) = self
            .idle
            .wait_timeout_while(self.count.lock().unwrap(), limit, |n| *n > 0)
            .unwrap();
        *count == 0
    }
}
pub(super) struct Guard<'a>(&'a Workers);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let mut count = self.0.count.lock().unwrap();
        *count -= 1;
        if *count == 0 {
            self.0.idle.notify_all();
        }
    }
}
static LIVE: Workers = Workers::new();

// Register before spawning so a close during launch cannot miss the worker.
pub(super) fn register() -> Guard<'static> {
    LIVE.register()
}

/// Call after closing the final window. Normal tab and Space changes never wait.
pub fn wait_for_renderers(limit: Duration) -> bool {
    LIVE.wait(limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closing_waits_for_each_supervisor_including_a_late_start() {
        let workers = Workers::new();
        let profile = workers.register();
        let preview = workers.register();
        assert!(!workers.wait(Duration::ZERO));
        drop(profile);
        assert!(!workers.wait(Duration::ZERO));
        std::thread::scope(|s| {
            s.spawn(move || drop(preview));
            assert!(workers.wait(Duration::from_secs(2)));
        });
        assert!(workers.wait(Duration::ZERO));
    }
}
