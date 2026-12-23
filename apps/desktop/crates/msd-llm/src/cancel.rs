//! One generation at a time. Stop keeps the partial answer.

#[derive(Debug, Default)]
pub struct CancelFlag {
    stopped: bool,
}

impl CancelFlag {
    pub fn stop(&mut self) {
        self.stopped = true;
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped
    }
}
