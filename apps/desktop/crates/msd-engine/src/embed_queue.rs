//! Embedding queue. BM25 search stays available while vectors are pending.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedState {
    Idle,
    Queued,
    Running,
    Ready,
    Failed,
}

#[derive(Debug, Clone)]
pub struct EmbedQueue {
    pub pending: usize,
    pub done: usize,
    pub state: EmbedState,
}

impl Default for EmbedQueue {
    fn default() -> Self {
        Self {
            pending: 0,
            done: 0,
            state: EmbedState::Idle,
        }
    }
}

impl EmbedQueue {
    pub fn enqueue(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        self.pending = self.pending.saturating_add(count);
        if self.state != EmbedState::Running {
            self.state = EmbedState::Queued;
        }
    }

    pub fn start(&mut self) {
        if self.pending > 0 {
            self.state = EmbedState::Running;
        }
    }

    pub fn complete_one(&mut self) {
        if self.pending == 0 {
            return;
        }
        self.pending -= 1;
        self.done = self.done.saturating_add(1);
        self.state = if self.pending == 0 {
            EmbedState::Ready
        } else {
            EmbedState::Running
        };
    }

    pub fn fail(&mut self) {
        self.state = EmbedState::Failed;
    }

    pub fn embeddings_enabled(&self) -> bool {
        matches!(self.state, EmbedState::Ready) && self.done > 0
    }
}

pub fn embeddings_enabled() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_reaches_ready_without_blocking_keyword_search() {
        let mut queue = EmbedQueue::default();
        queue.enqueue(2);
        queue.start();
        queue.complete_one();
        assert_eq!(queue.state, EmbedState::Running);
        queue.complete_one();
        assert!(queue.embeddings_enabled());
        assert!(!embeddings_enabled());
    }
}
