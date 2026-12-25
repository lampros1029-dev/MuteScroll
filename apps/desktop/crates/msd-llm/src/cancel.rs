//! Stop and the one-generation-at-a-time rule (ULTRAPLAN §4.6).
//! A second question while one streams waits ("queued"); Stop cancels the running one, or a
//! queued one by its request id. The partial answer stays, marked "Stopped".

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// How often a queued question checks for the free slot or its own Stop.
const QUEUE_POLL: Duration = Duration::from_millis(25);

#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Phase 1 name, kept for callers.
pub type CancelFlag = CancelToken;

impl CancelToken {
    /// Phase 1 name for [`CancelToken::cancel`].
    pub fn stop(&self) {
        self.cancel();
    }

    /// Phase 1 name for [`CancelToken::is_cancelled`].
    pub fn is_stopped(&self) -> bool {
        self.is_cancelled()
    }
}

#[derive(Default)]
struct Registry {
    running: Option<(String, CancelToken)>,
    queued: Vec<(String, CancelToken)>,
    announced: Vec<(String, CancelToken)>,
}

/// Serializes generations: the local model has one slot (`-np 1`).
#[derive(Default)]
pub struct GenerationGate {
    slot: Mutex<()>,
    registry: Mutex<Registry>,
}

/// Held while a generation runs. Dropping it lets the next queued question start.
pub struct GateGuard<'a> {
    gate: &'a GenerationGate,
    request_id: String,
    _slot: MutexGuard<'a, ()>,
}

impl Drop for GateGuard<'_> {
    fn drop(&mut self) {
        let mut registry = self.gate.registry();
        if registry
            .running
            .as_ref()
            .is_some_and(|(id, _)| *id == self.request_id)
        {
            registry.running = None;
        }
    }
}

/// A request known to [`GenerationGate::stop`] before it asks for the slot.
pub struct Announced<'a> {
    gate: &'a GenerationGate,
    request_id: String,
}

impl Drop for Announced<'_> {
    fn drop(&mut self) {
        let mut registry = self.gate.registry();
        if let Some(at) = registry
            .announced
            .iter()
            .position(|(id, _)| *id == self.request_id)
        {
            registry.announced.remove(at);
        }
    }
}

impl GenerationGate {
    /// The process-wide gate used by the app's Ask, summaries and the MCP `ask` tool.
    pub fn global() -> &'static GenerationGate {
        static GATE: OnceLock<GenerationGate> = OnceLock::new();
        GATE.get_or_init(GenerationGate::default)
    }

    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Let a Stop reach a request whose passages are still being looked up: it is known here
    /// until the returned value is dropped.
    pub fn announce(&self, request_id: &str, cancel: &CancelToken) -> Announced<'_> {
        self.registry()
            .announced
            .push((request_id.to_string(), cancel.clone()));
        Announced {
            gate: self,
            request_id: request_id.to_string(),
        }
    }

    /// Wait for the slot. `on_queued` runs once when another generation is still running.
    /// Returns `None` when the request was stopped while it waited.
    pub fn enter(
        &self,
        request_id: &str,
        cancel: &CancelToken,
        on_queued: &mut dyn FnMut(),
    ) -> Option<GateGuard<'_>> {
        let slot = match self.slot.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                self.registry()
                    .queued
                    .push((request_id.to_string(), cancel.clone()));
                on_queued();
                // Poll so a Stop on a queued question returns at once, not after the running one.
                let guard = loop {
                    if cancel.is_cancelled() {
                        self.registry().queued.retain(|(id, _)| id != request_id);
                        return None;
                    }
                    match self.slot.try_lock() {
                        Ok(guard) => break guard,
                        Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                            break poisoned.into_inner()
                        }
                        Err(std::sync::TryLockError::WouldBlock) => {
                            std::thread::sleep(QUEUE_POLL);
                        }
                    }
                };
                self.registry().queued.retain(|(id, _)| id != request_id);
                guard
            }
        };
        if cancel.is_cancelled() {
            return None;
        }
        self.registry().running = Some((request_id.to_string(), cancel.clone()));
        Some(GateGuard {
            gate: self,
            request_id: request_id.to_string(),
            _slot: slot,
        })
    }

    /// Stop one request (running, queued or announced), or the running one when `request_id` is
    /// `None`.
    pub fn stop(&self, request_id: Option<&str>) -> bool {
        let registry = self.registry();
        let mut stopped = false;
        if let Some((id, token)) = &registry.running {
            if request_id.is_none_or(|wanted| wanted == id) {
                token.cancel();
                stopped = true;
            }
        }
        if let Some(wanted) = request_id {
            for (id, token) in registry.queued.iter().chain(&registry.announced) {
                if id == wanted {
                    token.cancel();
                    stopped = true;
                }
            }
        }
        stopped
    }

    /// Request id of the running generation, if any.
    pub fn running(&self) -> Option<String> {
        self.registry().running.as_ref().map(|(id, _)| id.clone())
    }

    /// Number of questions waiting for the slot.
    pub fn queued(&self) -> usize {
        self.registry().queued.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn tokens_share_state() {
        let token = CancelToken::new();
        let copy = token.clone();
        assert!(!copy.is_cancelled());
        token.cancel();
        assert!(copy.is_cancelled());
        assert!(copy.is_stopped());
    }

    #[test]
    fn a_stop_reaches_a_request_that_has_not_asked_for_the_slot_yet() {
        let gate = GenerationGate::default();
        let cancel = CancelToken::new();
        let known = gate.announce("a", &cancel);
        assert!(!gate.stop(Some("b")));
        assert!(!gate.stop(None), "nothing runs yet");
        assert!(!cancel.is_cancelled());
        assert!(gate.stop(Some("a")));
        assert!(gate.enter("a", &cancel, &mut || {}).is_none());
        drop(known);
        assert!(!gate.stop(Some("a")), "forgotten once it is over");
    }

    #[test]
    fn second_request_waits_and_stop_reaches_the_running_one() {
        let gate = Arc::new(GenerationGate::default());
        let first = CancelToken::new();
        let guard = gate.enter("a", &first, &mut || {}).unwrap();
        assert_eq!(gate.running().as_deref(), Some("a"));

        let gate2 = Arc::clone(&gate);
        let second = CancelToken::new();
        let second_clone = second.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let mut queued = false;
            let entered = gate2
                .enter("b", &second_clone, &mut || queued = true)
                .map(|_guard| ());
            tx.send((queued, entered.is_some())).unwrap();
        });
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(gate.queued(), 1);
        assert!(gate.stop(None));
        assert!(first.is_cancelled());
        assert!(!second.is_cancelled());
        drop(guard);
        let (queued, entered) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        handle.join().unwrap();
        assert!(queued);
        assert!(entered);
        assert!(gate.running().is_none());
    }

    #[test]
    fn a_queued_request_can_be_stopped_before_it_starts() {
        let gate = Arc::new(GenerationGate::default());
        let first = CancelToken::new();
        let guard = gate.enter("a", &first, &mut || {}).unwrap();
        let gate2 = Arc::clone(&gate);
        let queued = CancelToken::new();
        let queued_clone = queued.clone();
        let handle =
            std::thread::spawn(move || gate2.enter("b", &queued_clone, &mut || {}).is_some());
        std::thread::sleep(Duration::from_millis(100));
        assert!(gate.stop(Some("b")));
        drop(guard);
        assert!(!handle.join().unwrap());
        assert!(!first.is_cancelled());
    }

    #[test]
    fn a_stopped_queued_request_returns_while_the_first_still_runs() {
        let gate = Arc::new(GenerationGate::default());
        let first = CancelToken::new();
        let guard = gate.enter("a", &first, &mut || {}).unwrap();
        let gate2 = Arc::clone(&gate);
        let queued = CancelToken::new();
        let queued_clone = queued.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let entered = gate2.enter("b", &queued_clone, &mut || {}).is_some();
            tx.send(entered).unwrap();
        });
        std::thread::sleep(Duration::from_millis(100));
        assert!(gate.stop(Some("b")));
        // The first answer keeps its slot; the stopped one must not wait for it.
        let entered = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(!entered);
        assert_eq!(gate.queued(), 0);
        assert_eq!(gate.running().as_deref(), Some("a"));
        drop(guard);
    }
}
