//! When the bridge may start the app (R3-N3).
//!
//! The installer holds the setup mutex from `.onInit`, but an in-app update stops the app's pipe
//! first, then its models, then starts the installer: for that gap the app writes
//! `state\update-installing` (Unix milliseconds) before it stops the pipe. A fresh marker counts
//! like the mutex. Once the mutex has been seen, its end (the installer finished) is what
//! matters, so a still-fresh marker no longer holds the launch back.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use msd_types::paths::{install_handover_marker, INSTALL_HANDOVER_HOLD_MS};

/// A marker written up to this far in the future (clock changes) still counts.
const FUTURE_SLACK_MS: u64 = 5_000;

fn unix_ms(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The marker in `root` was written less than [`INSTALL_HANDOVER_HOLD_MS`] before `now`.
pub fn marker_fresh(marker: &Path, now: SystemTime) -> bool {
    let Ok(text) = std::fs::read_to_string(marker) else {
        return false;
    };
    let Ok(written) = text.trim().parse::<u64>() else {
        return false;
    };
    let now = unix_ms(now);
    if written > now {
        return written - now <= FUTURE_SLACK_MS;
    }
    now - written < INSTALL_HANDOVER_HOLD_MS
}

/// One connect loop's launch decision.
#[derive(Debug)]
pub struct LaunchGate {
    marker: PathBuf,
    seen_setup: bool,
}

impl LaunchGate {
    pub fn new(data_root: &Path) -> Self {
        Self {
            marker: install_handover_marker(data_root),
            seen_setup: false,
        }
    }

    /// Called on each pass with whether the installer's setup mutex exists right now.
    pub fn may_launch(&mut self, setup_running: bool, now: SystemTime) -> bool {
        if setup_running {
            self.seen_setup = true;
            return false;
        }
        self.seen_setup || !marker_fresh(&self.marker, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("MSD_TEST_SCRATCH")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("msd-handover-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("state")).unwrap();
        dir
    }

    #[test]
    fn a_fresh_handover_marker_holds_the_launch_until_the_installer_has_run() {
        let root = scratch("gate");
        let now = SystemTime::now();
        let mut gate = LaunchGate::new(&root);
        assert!(gate.may_launch(false, now), "no marker: launch as before");

        std::fs::write(install_handover_marker(&root), unix_ms(now).to_string()).unwrap();
        let mut gate = LaunchGate::new(&root);
        assert!(!gate.may_launch(false, now), "the app just handed over");
        assert!(!gate.may_launch(false, now + Duration::from_secs(30)));
        assert!(
            !gate.may_launch(true, now + Duration::from_secs(31)),
            "installer running"
        );
        assert!(
            gate.may_launch(false, now + Duration::from_secs(40)),
            "the installer finished: start the new version"
        );

        // A marker the installer never followed (it failed to start) expires.
        let mut gate = LaunchGate::new(&root);
        assert!(!gate.may_launch(
            false,
            now + Duration::from_millis(INSTALL_HANDOVER_HOLD_MS - 1)
        ));
        assert!(gate.may_launch(false, now + Duration::from_millis(INSTALL_HANDOVER_HOLD_MS)));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn odd_markers_do_not_hold_the_launch_for_long() {
        let root = scratch("odd");
        let marker = install_handover_marker(&root);
        let now = SystemTime::now();
        std::fs::write(&marker, "not a time").unwrap();
        assert!(!marker_fresh(&marker, now));
        std::fs::write(&marker, (unix_ms(now) + 3_000).to_string()).unwrap();
        assert!(marker_fresh(&marker, now), "small clock skew");
        std::fs::write(&marker, (unix_ms(now) + 3_600_000).to_string()).unwrap();
        assert!(
            !marker_fresh(&marker, now),
            "an hour ahead is not a handover"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
