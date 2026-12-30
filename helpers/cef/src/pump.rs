//! CEF schedules UI work from arbitrary threads. Only the main thread may
//! pump it. The bounded wakeup carries no work of its own, so it is safe to
//! coalesce it with another timer change or a notification from stdin.
use std::{
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

// CEF doesn't provide a callback for every task. See
// CefBrowserProcessHandler::OnScheduleMessagePumpWork.
const MAX_INTERVAL: Duration = Duration::from_millis(33);

#[derive(Default)]
struct Schedule(Option<Instant>);

impl Schedule {
    fn request(&mut self, now: Instant, delay_ms: i64) {
        // A delayed request replaces the last timer, but cannot take
        // back work that is already due.
        if self.0.is_none_or(|t| t > now) {
            let delay = Duration::from_millis(delay_ms.max(0) as u64);
            self.0 = Some(now + delay.min(MAX_INTERVAL));
        }
    }

    fn begin(&mut self, now: Instant) {
        // An early command can cause a turn before the timer fires.
        if self.0.is_some_and(|t| t <= now) {
            self.0 = None;
        }
    }

    fn deadline(&self, turn: Instant) -> Instant {
        let latest = turn + MAX_INTERVAL;
        self.0.map_or(latest, |t| t.min(latest))
    }
}

pub(super) struct Pump {
    schedule: Arc<Mutex<Schedule>>,
    notify: mpsc::SyncSender<()>,
    wake: mpsc::Receiver<()>,
}

impl Pump {
    pub fn new() -> Self {
        let (notify, wake) = mpsc::sync_channel(1);
        Self {
            schedule: Arc::default(),
            notify,
            wake,
        }
    }

    pub fn callback(&self) -> Arc<dyn Fn(i64) + Send + Sync> {
        let schedule = self.schedule.clone();
        let notify = self.notify.clone();
        Arc::new(move |delay_ms| {
            schedule.lock().unwrap().request(Instant::now(), delay_ms);
            let _ = notify.try_send(());
        })
    }

    pub fn channel<T>(&self) -> (impl Fn(T) -> bool + use<T>, mpsc::Receiver<T>) {
        let (send, commands) = mpsc::sync_channel(256);
        let notify = self.notify.clone();
        let post = move |message| {
            if send.send(message).is_err() {
                return false;
            }
            let _ = notify.try_send(());
            true
        };
        (post, commands)
    }

    pub fn begin(&self) -> Instant {
        let mut schedule = self.schedule.lock().unwrap();
        let now = Instant::now();
        schedule.begin(now);
        now
    }

    pub fn wait<T>(
        &self,
        commands: &mpsc::Receiver<T>,
        turn: Instant,
    ) -> Result<T, mpsc::RecvTimeoutError> {
        loop {
            match commands.try_recv() {
                Ok(command) => return Ok(command),
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err(mpsc::RecvTimeoutError::Disconnected);
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
            let deadline = self.schedule.lock().unwrap().deadline(turn);
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(mpsc::RecvTimeoutError::Timeout);
            }
            // A wakeup may be stale or may just move a deadline. Neither
            // case should trigger an extra turn or reset the fallback.
            self.wake.recv_timeout(remaining)?;
        }
    }
}

// With the external pump CEF only runs Chromium tasks. The embedder
// must also dispatch OS events for native windows, including DevTools.
pub(super) fn run() -> bool {
    #[cfg(target_os = "linux")]
    native_events();
    #[cfg(target_os = "macos")]
    let running = crate::mac::drain();
    #[cfg(windows)]
    let running = native_events();
    #[cfg(not(any(windows, target_os = "macos")))]
    let running = true;
    cef::do_message_loop_work();
    running
}

#[cfg(target_os = "linux")]
fn native_events() {
    #[link(name = "glib-2.0")]
    unsafe extern "C" {
        fn g_main_context_iteration(context: *mut std::ffi::c_void, may_block: i32) -> i32;
    }

    // Bound a busy stream so commands and CEF timers still get a turn.
    for _ in 0..8 {
        // SAFETY: null selects the default context on this UI thread,
        // and FALSE requests a nonblocking iteration.
        if unsafe { g_main_context_iteration(std::ptr::null_mut(), 0) } == 0 {
            break;
        }
    }
}

#[cfg(windows)]
fn native_events() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage, WM_QUIT,
    };

    for _ in 0..32 {
        let mut message = MSG::default();
        // SAFETY: a null HWND selects messages for this UI thread. The two
        // dispatch calls receive only a message just retrieved from its queue.
        unsafe {
            if PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) == 0 {
                break;
            }
            if message.message == WM_QUIT {
                return false;
            }
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_commands_keep_the_latest_delayed_request() {
        let mut schedule = Schedule::default();
        let start = Instant::now();
        schedule.request(start, 5);
        schedule.request(start, 18);
        let early = start + Duration::from_millis(6);
        schedule.begin(early);
        let due = start + Duration::from_millis(18);
        assert_eq!(schedule.deadline(early), due);
        schedule.begin(due);
        assert_eq!(schedule.deadline(due), due + MAX_INTERVAL);
    }

    #[test]
    fn one_turn_has_an_absolute_upper_bound() {
        let mut schedule = Schedule::default();
        let start = Instant::now();
        schedule.request(start + Duration::from_millis(15), i64::MAX);
        assert_eq!(schedule.deadline(start), start + MAX_INTERVAL);
        schedule.request(start + Duration::from_millis(16), i64::MIN);
        schedule.request(start + Duration::from_millis(17), 10);
        assert_eq!(schedule.deadline(start), start + Duration::from_millis(16));
    }

    #[test]
    fn coalescing_notifications_preserves_work_and_input() {
        let pump = Pump::new();
        let (post, commands) = pump.channel();
        let turn = pump.begin();
        let request = pump.callback();
        std::thread::spawn(move || {
            for _ in 0..1024 {
                request(20);
            }
            request(0);
            for command in [10, 11] {
                assert!(post(command));
            }
        })
        .join()
        .unwrap();
        assert_eq!(pump.wait(&commands, turn), Ok(10));
        assert_eq!(pump.wait(&commands, turn), Ok(11));
        assert_eq!(
            pump.wait(&commands, turn),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert!(pump.schedule.lock().unwrap().deadline(turn) <= Instant::now());
    }
}
