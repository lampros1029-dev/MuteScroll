//! Download state machine for the Components panel. Network fetch lands later.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadState {
    Queued,
    Downloading,
    Verifying,
    Ready,
    Paused,
    WaitingForInternet,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadJob {
    pub id: String,
    pub state: DownloadState,
    pub received: u64,
    pub total: u64,
    pub error: Option<String>,
}

impl DownloadJob {
    pub fn queued(id: impl Into<String>, total: u64) -> Self {
        Self {
            id: id.into(),
            state: DownloadState::Queued,
            received: 0,
            total,
            error: None,
        }
    }

    pub fn start(&mut self) {
        if matches!(
            self.state,
            DownloadState::Queued | DownloadState::Paused | DownloadState::WaitingForInternet
        ) {
            self.state = DownloadState::Downloading;
            self.error = None;
        }
    }

    pub fn pause(&mut self) {
        if self.state == DownloadState::Downloading {
            self.state = DownloadState::Paused;
        }
    }

    pub fn resume(&mut self) {
        if self.state == DownloadState::Paused {
            self.state = DownloadState::Downloading;
        }
    }

    pub fn cancel(&mut self) {
        if !matches!(self.state, DownloadState::Ready) {
            self.state = DownloadState::Queued;
            self.received = 0;
            self.error = None;
        }
    }

    pub fn wait_for_internet(&mut self) {
        if self.state == DownloadState::Downloading {
            self.state = DownloadState::WaitingForInternet;
        }
    }

    pub fn add_bytes(&mut self, count: u64) {
        if self.state != DownloadState::Downloading {
            return;
        }
        self.received = self.received.saturating_add(count).min(self.total);
        if self.total > 0 && self.received >= self.total {
            self.state = DownloadState::Verifying;
        }
    }

    pub fn finish_verify(&mut self, hash_ok: bool) {
        if self.state != DownloadState::Verifying {
            return;
        }
        if hash_ok {
            self.state = DownloadState::Ready;
            self.error = None;
        } else {
            self.state = DownloadState::Failed;
            self.error = Some("The downloaded file did not match the pinned hash.".into());
        }
    }

    pub fn progress_pct(&self) -> Option<u8> {
        if self.total == 0 {
            return None;
        }
        Some(((self.received.saturating_mul(100)) / self.total).min(100) as u8)
    }
}

pub fn state_label(state: DownloadState) -> &'static str {
    match state {
        DownloadState::Queued => "Queued",
        DownloadState::Downloading => "Downloading",
        DownloadState::Verifying => "Verifying",
        DownloadState::Ready => "Ready",
        DownloadState::Paused => "Paused",
        DownloadState::WaitingForInternet => "Waiting for internet",
        DownloadState::Failed => "Failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_resume_and_hash_fail() {
        let mut job = DownloadJob::queued("chat-starter", 100);
        job.start();
        job.add_bytes(40);
        assert_eq!(job.progress_pct(), Some(40));
        job.pause();
        assert_eq!(job.state, DownloadState::Paused);
        job.resume();
        job.add_bytes(60);
        assert_eq!(job.state, DownloadState::Verifying);
        job.finish_verify(false);
        assert_eq!(job.state, DownloadState::Failed);
        assert_eq!(state_label(job.state), "Failed");
    }
}
