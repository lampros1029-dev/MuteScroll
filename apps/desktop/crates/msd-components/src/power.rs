//! Keep the PC awake while a download runs, only on AC power (plan 4.3 and 6.7):
//! `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` on the download thread, cleared
//! when the download ends or the PC goes on battery. The display may still turn off.

use std::time::{Duration, Instant};

/// How often a running download re-checks the power source.
const RECHECK: Duration = Duration::from_secs(30);

/// `Some(true)` on AC power, `Some(false)` on battery, `None` when Windows does not know
/// (desktops without a battery report AC).
#[cfg(windows)]
pub fn on_ac_power() -> Option<bool> {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: valid out pointer to a SYSTEM_POWER_STATUS.
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return None;
    }
    ac_line(status.ACLineStatus)
}

#[cfg(not(windows))]
pub fn on_ac_power() -> Option<bool> {
    None
}

/// `ACLineStatus`: 0 offline, 1 online, 255 unknown.
pub fn ac_line(status: u8) -> Option<bool> {
    match status {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// Sleep is blocked only when Windows reports AC power (never on battery or when unknown).
pub fn keep_awake_allowed(ac: Option<bool>) -> bool {
    ac == Some(true)
}

#[cfg(windows)]
fn set_awake(on: bool) {
    use windows_sys::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
    };
    let flags = if on {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // SAFETY: plain flag call; it only affects this thread's execution state.
    unsafe { SetThreadExecutionState(flags) };
}

#[cfg(not(windows))]
fn set_awake(_on: bool) {}

/// Held by the download thread for one download. Dropping it lets the PC sleep again.
pub struct AwakeGuard {
    active: bool,
    checked: Instant,
    probe: fn() -> Option<bool>,
}

impl AwakeGuard {
    pub fn begin() -> Self {
        Self::with_probe(on_ac_power)
    }

    /// Same, with a power-source probe (tests).
    pub fn with_probe(probe: fn() -> Option<bool>) -> Self {
        let mut guard = Self {
            active: false,
            checked: Instant::now(),
            probe,
        };
        guard.apply(keep_awake_allowed(probe()));
        guard
    }

    /// Re-check the power source at most every 30 s (called from the progress callback).
    pub fn refresh(&mut self) {
        if self.checked.elapsed() >= RECHECK {
            self.recheck();
        }
    }

    /// Re-check the power source now.
    pub fn recheck(&mut self) {
        self.checked = Instant::now();
        self.apply(keep_awake_allowed((self.probe)()));
    }

    /// True while this guard keeps the PC awake.
    pub fn is_active(&self) -> bool {
        self.active
    }

    fn apply(&mut self, want: bool) {
        if want != self.active {
            set_awake(want);
            self.active = want;
        }
    }
}

impl Drop for AwakeGuard {
    fn drop(&mut self) {
        if self.active {
            set_awake(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU8, Ordering};

    #[test]
    fn only_ac_power_keeps_the_pc_awake() {
        assert_eq!(ac_line(0), Some(false));
        assert_eq!(ac_line(1), Some(true));
        assert_eq!(ac_line(255), None);
        assert!(keep_awake_allowed(Some(true)));
        assert!(!keep_awake_allowed(Some(false)));
        assert!(!keep_awake_allowed(None));
        // Reading the power source never fails, whatever this PC is.
        let _ = on_ac_power();
    }

    static LINE: AtomicU8 = AtomicU8::new(1);
    fn fake_line() -> Option<bool> {
        ac_line(LINE.load(Ordering::SeqCst))
    }

    #[test]
    fn the_guard_follows_the_power_source() {
        LINE.store(1, Ordering::SeqCst);
        let mut guard = AwakeGuard::with_probe(fake_line);
        assert!(guard.is_active());
        LINE.store(0, Ordering::SeqCst);
        guard.refresh(); // within 30 s: no new check
        assert!(guard.is_active());
        guard.recheck(); // unplugged: sleep allowed again
        assert!(!guard.is_active());
        LINE.store(1, Ordering::SeqCst);
        guard.recheck();
        assert!(guard.is_active());
        drop(guard);
        LINE.store(0, Ordering::SeqCst);
        assert!(!AwakeGuard::with_probe(fake_line).is_active());
    }
}
