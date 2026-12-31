//! Streaming with Stop and hard limits (ULTRAPLAN §4.6).
//! The model streams on a worker thread. The caller's loop forwards text in small batches
//! (about every 50 ms), shows "Still reading the sources on this PC" after 15 s without a first
//! token, stops at the first-token and total limits, and returns within about 2 s of Stop even
//! when the server has not produced a token yet. The worker streams through
//! [`ChatModel::stream_until`], so the model sees Stop while it still reads the prompt (the
//! runtime then drops the HTTP request and llama-server frees the slot); after the first token
//! the worker's `on_delta` also returns `false` at the next piece.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use msd_types::{ChatMessage, ChatModel, GenOutcome, GenParams};

use crate::cancel::CancelToken;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub first_token: Duration,
    pub total: Duration,
    pub slow_notice: Duration,
    /// How long to wait for the worker after Stop before returning anyway.
    pub stop_grace: Duration,
    pub flush_every: Duration,
}

impl Limits {
    /// CPU limits: first token 90 s, total 300 s.
    pub fn cpu() -> Self {
        Self {
            first_token: Duration::from_secs(90),
            total: Duration::from_secs(300),
            slow_notice: Duration::from_secs(15),
            stop_grace: Duration::from_millis(1500),
            flush_every: Duration::from_millis(50),
        }
    }

    /// GPU limits: first token 30 s, total 120 s.
    pub fn gpu() -> Self {
        Self {
            first_token: Duration::from_secs(30),
            total: Duration::from_secs(120),
            ..Self::cpu()
        }
    }

    pub fn for_seconds(first_token_s: u64, total_s: u64) -> Self {
        Self {
            first_token: Duration::from_secs(first_token_s),
            total: Duration::from_secs(total_s),
            ..Self::cpu()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    Finished,
    User,
    /// The model did not finish loading within [`LOAD_WAIT`].
    LoadTimeout,
    FirstTokenTimeout,
    TotalTimeout,
}

#[derive(Debug, Clone)]
pub struct StreamResult {
    pub text: String,
    pub reason: StopReason,
    pub outcome: Option<GenOutcome>,
    pub first_token_after: Option<Duration>,
}

impl StreamResult {
    pub fn stopped(&self) -> bool {
        self.reason != StopReason::Finished
    }
}

pub enum StreamEvent<'a> {
    Delta(&'a str),
    /// The request waits for the model to load (sent once, after [`LOADING_NOTICE`]).
    Loading,
    /// The model has the request now (only after `Loading`).
    Reading,
    /// No first token after `slow_notice`.
    Slow,
}

enum Msg {
    /// The request reached the model (after a model load or an earlier generation), with the
    /// extra first-token time of a freshly loaded model.
    Started(Duration),
    Piece(String),
    Done(Result<GenOutcome, String>),
}

/// Longest wait for the request to reach the model (a model load: the runtime's own health
/// limit is 300 s). The first-token and total limits count from the request, not this wait.
pub const LOAD_WAIT: Duration = Duration::from_secs(300);

/// A warm model takes the request at once; after this long the person is told that it loads.
pub const LOADING_NOTICE: Duration = Duration::from_millis(1500);

/// Stream one reply. `on_event` sees batched text and the slow notice.
pub fn stream_cancellable(
    model: Arc<dyn ChatModel>,
    messages: Vec<ChatMessage>,
    params: GenParams,
    cancel: &CancelToken,
    limits: &Limits,
    on_event: &mut dyn FnMut(StreamEvent<'_>),
) -> Result<StreamResult, String> {
    let (tx, rx) = mpsc::channel::<Msg>();
    let halt = Arc::new(AtomicBool::new(false));
    let worker_halt = Arc::clone(&halt);
    let spawned = std::thread::Builder::new()
        .name("msd-llm-stream".into())
        .spawn(move || {
            let piece_tx = tx.clone();
            let mut on_delta = |piece: &str| {
                if worker_halt.load(Ordering::SeqCst) {
                    return false;
                }
                piece_tx.send(Msg::Piece(piece.to_string())).is_ok()
            };
            let halted = || worker_halt.load(Ordering::SeqCst);
            let started_tx = tx.clone();
            let mut on_started = |extra: Duration| {
                let _ = started_tx.send(Msg::Started(extra));
            };
            let result = model.stream_until_started(
                &messages,
                &params,
                &halted,
                &mut on_started,
                &mut on_delta,
            );
            let _ = tx.send(Msg::Done(result));
        });
    if let Err(err) = spawned {
        return Err(format!("Could not start the answer: {err}"));
    }

    let started = Instant::now();
    // The limits count from the request: a question asked while the model loads, or while the
    // start-up warm-up holds it, is not timed out by that wait (found by the native E2E run).
    let mut request_at: Option<Instant> = None;
    // A freshly loaded model gets the runtime's longer first-token limit here as well: without
    // it the first answer after a start ended at the usual 30 s (30 Dec 2026).
    let mut cold_extra = Duration::ZERO;
    let mut loading_sent = false;
    let mut text = String::new();
    let mut pending = String::new();
    let mut last_flush = Instant::now();
    let mut first_token_after: Option<Duration> = None;
    let mut slow_sent = false;
    let poll = Duration::from_millis(25);

    let flush = |pending: &mut String, on_event: &mut dyn FnMut(StreamEvent<'_>)| {
        if !pending.is_empty() {
            on_event(StreamEvent::Delta(pending));
            pending.clear();
        }
    };

    loop {
        let (clock, allowance) = match request_at {
            Some(at) => (at.elapsed(), cold_extra),
            None => (started.elapsed(), LOAD_WAIT),
        };
        let reason = if cancel.is_cancelled() {
            Some(StopReason::User)
        } else if request_at.is_none() && clock >= limits.first_token.min(limits.total) + allowance
        {
            Some(StopReason::LoadTimeout)
        } else if first_token_after.is_none() && clock >= limits.first_token + allowance {
            Some(StopReason::FirstTokenTimeout)
        } else if clock >= limits.total + allowance {
            Some(StopReason::TotalTimeout)
        } else {
            None
        };
        if let Some(reason) = reason {
            halt.store(true, Ordering::SeqCst);
            flush(&mut pending, on_event);
            // Give the worker a moment to drop the stream cleanly, then return regardless.
            let deadline = Instant::now() + limits.stop_grace;
            let mut outcome = None;
            while Instant::now() < deadline {
                match rx.recv_timeout(poll) {
                    Ok(Msg::Done(result)) => {
                        outcome = result.ok();
                        break;
                    }
                    Ok(Msg::Started(_) | Msg::Piece(_)) => {}
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            return Ok(StreamResult {
                text,
                reason,
                outcome,
                first_token_after,
            });
        }
        if request_at.is_none() && !loading_sent && clock >= LOADING_NOTICE {
            loading_sent = true;
            on_event(StreamEvent::Loading);
        }
        if !slow_sent
            && first_token_after.is_none()
            && request_at.is_some_and(|at| at.elapsed() >= limits.slow_notice)
        {
            slow_sent = true;
            on_event(StreamEvent::Slow);
        }
        match rx.recv_timeout(poll) {
            Ok(Msg::Started(extra)) => {
                if request_at.is_none() {
                    request_at = Some(Instant::now());
                    cold_extra = extra;
                    if loading_sent {
                        on_event(StreamEvent::Reading);
                    }
                }
            }
            Ok(Msg::Piece(piece)) => {
                if first_token_after.is_none() {
                    first_token_after = Some(started.elapsed());
                }
                text.push_str(&piece);
                pending.push_str(&piece);
                if last_flush.elapsed() >= limits.flush_every {
                    flush(&mut pending, on_event);
                    last_flush = Instant::now();
                }
            }
            Ok(Msg::Done(result)) => {
                // Pieces sent before Done are already in the channel order, so `text` is complete.
                flush(&mut pending, on_event);
                let outcome = result?;
                let reason = if outcome.cancelled && cancel.is_cancelled() {
                    StopReason::User
                } else {
                    StopReason::Finished
                };
                if text.is_empty() && !outcome.text.is_empty() {
                    text = outcome.text.clone();
                    on_event(StreamEvent::Delta(&text));
                }
                return Ok(StreamResult {
                    text,
                    reason,
                    outcome: Some(outcome),
                    first_token_after,
                });
            }
            Err(RecvTimeoutError::Timeout) => {
                if last_flush.elapsed() >= limits.flush_every {
                    flush(&mut pending, on_event);
                    last_flush = Instant::now();
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                flush(&mut pending, on_event);
                return Err("The answer stopped. Restarting the model…".into());
            }
        }
    }
}

/// Text appended to a partial answer after Stop.
pub fn stopped_suffix() -> &'static str {
    "Stopped"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeChatModel;
    use msd_types::ChatRole;

    fn messages() -> Vec<ChatMessage> {
        vec![ChatMessage {
            role: ChatRole::User,
            content: "Hello".into(),
        }]
    }

    #[test]
    fn streams_the_whole_reply_in_batches() {
        let model =
            Arc::new(FakeChatModel::new("fake", 4096).with_replies(["One two three four."]));
        let mut seen = String::new();
        let result = stream_cancellable(
            model,
            messages(),
            GenParams::default(),
            &CancelToken::new(),
            &Limits::cpu(),
            &mut |event| {
                if let StreamEvent::Delta(text) = event {
                    seen.push_str(text);
                }
            },
        )
        .unwrap();
        assert_eq!(result.reason, StopReason::Finished);
        assert_eq!(result.text, "One two three four.");
        assert_eq!(seen, result.text);
        assert!(result.first_token_after.is_some());
    }

    #[test]
    fn stop_returns_within_two_seconds_even_before_the_first_token() {
        // The fake server spends 10 s "reading the prompt"; Stop reaches it through
        // `stream_until`, so the worker ends too instead of waiting for a first token.
        let model = Arc::new(
            FakeChatModel::new("slow", 4096)
                .with_replies(["Late answer."])
                .with_first_delay(Duration::from_secs(10)),
        );
        let probe = Arc::clone(&model);
        let cancel = CancelToken::new();
        let stopper = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            stopper.cancel();
        });
        let started = Instant::now();
        let result = stream_cancellable(
            model,
            messages(),
            GenParams::default(),
            &cancel,
            &Limits::cpu(),
            &mut |_| {},
        )
        .unwrap();
        let took = started.elapsed();
        assert_eq!(result.reason, StopReason::User);
        assert!(took < Duration::from_millis(2300), "Stop took {took:?}");
        assert!(
            result.outcome.as_ref().is_some_and(|o| o.cancelled),
            "the model reported the cancel before its first token"
        );
        assert!(result.text.is_empty());
        assert_eq!(probe.active_streams(), 0, "the worker is free");
        assert!(probe.cancelled_before_first_piece() >= 1);
    }

    #[test]
    fn a_model_without_its_own_hook_still_stops_at_the_next_piece() {
        // Only `stream` is implemented: the contract's default `stream_until` checks the flag
        // at each piece.
        struct Plain;
        impl ChatModel for Plain {
            fn model_id(&self) -> String {
                "plain".into()
            }
            fn context_tokens(&self) -> u32 {
                4096
            }
            fn count_tokens(&self, text: &str) -> u32 {
                text.len() as u32
            }
            fn stream(
                &self,
                _: &[ChatMessage],
                _: &GenParams,
                on_delta: &mut dyn FnMut(&str) -> bool,
            ) -> Result<GenOutcome, String> {
                let mut outcome = GenOutcome::default();
                for _ in 0..200 {
                    std::thread::sleep(Duration::from_millis(20));
                    if !on_delta("x ") {
                        outcome.cancelled = true;
                        break;
                    }
                    outcome.text.push_str("x ");
                }
                Ok(outcome)
            }
        }
        let cancel = CancelToken::new();
        let mut pieces = 0;
        let result = stream_cancellable(
            Arc::new(Plain),
            messages(),
            GenParams::default(),
            &cancel,
            &Limits::cpu(),
            &mut |event| {
                if let StreamEvent::Delta(_) = event {
                    pieces += 1;
                    if pieces == 2 {
                        cancel.cancel();
                    }
                }
            },
        )
        .unwrap();
        assert_eq!(result.reason, StopReason::User);
        assert!(result.outcome.is_some_and(|o| o.cancelled));
    }

    #[test]
    fn stop_mid_answer_keeps_the_partial_text_and_frees_the_worker() {
        let model = Arc::new(
            FakeChatModel::new("fake", 4096)
                .with_replies(["a b c d e f g h i j k l m n o p q r s t u v w x y z"])
                .with_piece_delay(Duration::from_millis(40)),
        );
        let probe = Arc::clone(&model);
        let cancel = CancelToken::new();
        let mut pieces = 0;
        let result = stream_cancellable(
            model,
            messages(),
            GenParams::default(),
            &cancel,
            &Limits::cpu(),
            &mut |event| {
                if let StreamEvent::Delta(_) = event {
                    pieces += 1;
                    if pieces == 3 {
                        cancel.cancel();
                    }
                }
            },
        )
        .unwrap();
        assert_eq!(result.reason, StopReason::User);
        assert!(!result.text.is_empty());
        assert!(result.text.len() < 51);
        assert!(result.outcome.is_some_and(|o| o.cancelled));
        assert_eq!(probe.active_streams(), 0);
    }

    #[test]
    fn first_token_timeout_and_slow_notice() {
        let model = Arc::new(
            FakeChatModel::new("stuck", 4096)
                .with_replies(["Never."])
                .with_first_delay(Duration::from_secs(5)),
        );
        let limits = Limits {
            first_token: Duration::from_millis(400),
            slow_notice: Duration::from_millis(150),
            stop_grace: Duration::from_millis(100),
            ..Limits::cpu()
        };
        let mut slow = false;
        let result = stream_cancellable(
            model,
            messages(),
            GenParams::default(),
            &CancelToken::new(),
            &limits,
            &mut |event| {
                if let StreamEvent::Slow = event {
                    slow = true;
                }
            },
        )
        .unwrap();
        assert_eq!(result.reason, StopReason::FirstTokenTimeout);
        assert!(slow);
    }

    /// Reaches the model only after `load` (a model load, or the start-up warm-up holding the
    /// slot), then answers after `think`.
    struct Loading {
        load: Duration,
        think: Duration,
        /// Extra first-token time the runtime grants a freshly loaded model.
        cold: Duration,
    }

    impl ChatModel for Loading {
        fn model_id(&self) -> String {
            "loading".into()
        }
        fn context_tokens(&self) -> u32 {
            4096
        }
        fn count_tokens(&self, text: &str) -> u32 {
            text.len() as u32
        }
        fn stream(
            &self,
            _: &[ChatMessage],
            _: &GenParams,
            on_delta: &mut dyn FnMut(&str) -> bool,
        ) -> Result<GenOutcome, String> {
            std::thread::sleep(self.think);
            on_delta("Answer.");
            Ok(GenOutcome {
                text: "Answer.".into(),
                ..GenOutcome::default()
            })
        }
        fn stream_until_started(
            &self,
            messages: &[ChatMessage],
            params: &GenParams,
            cancelled: &dyn Fn() -> bool,
            on_started: &mut dyn FnMut(Duration),
            on_delta: &mut dyn FnMut(&str) -> bool,
        ) -> Result<GenOutcome, String> {
            std::thread::sleep(self.load);
            on_started(self.cold);
            self.stream_until(messages, params, cancelled, on_delta)
        }
    }

    #[test]
    fn the_first_token_limit_counts_from_the_request_not_from_the_model_load() {
        let limits = Limits {
            first_token: Duration::from_millis(400),
            stop_grace: Duration::from_millis(100),
            ..Limits::cpu()
        };
        // A 900 ms load, then a quick answer: no timeout.
        let loaded = stream_cancellable(
            Arc::new(Loading {
                load: Duration::from_millis(900),
                think: Duration::from_millis(50),
                cold: Duration::ZERO,
            }),
            messages(),
            GenParams::default(),
            &CancelToken::new(),
            &limits,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(loaded.reason, StopReason::Finished);
        assert_eq!(loaded.text, "Answer.");
        // A quick load, then no token within the limit: timed out from the request.
        let stuck = stream_cancellable(
            Arc::new(Loading {
                load: Duration::from_millis(50),
                think: Duration::from_millis(1500),
                cold: Duration::ZERO,
            }),
            messages(),
            GenParams::default(),
            &CancelToken::new(),
            &limits,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(stuck.reason, StopReason::FirstTokenTimeout);
        // The same wait right after a model load: the runtime's extra time counts here too.
        let cold = stream_cancellable(
            Arc::new(Loading {
                load: Duration::from_millis(50),
                think: Duration::from_millis(1500),
                cold: Duration::from_secs(5),
            }),
            messages(),
            GenParams::default(),
            &CancelToken::new(),
            &limits,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(cold.reason, StopReason::Finished);
        assert_eq!(cold.text, "Answer.");
    }

    #[test]
    fn a_long_load_is_announced_once_and_then_the_reading() {
        let mut seen = Vec::new();
        let result = stream_cancellable(
            Arc::new(Loading {
                load: LOADING_NOTICE + Duration::from_millis(600),
                think: Duration::from_millis(50),
                cold: Duration::ZERO,
            }),
            messages(),
            GenParams::default(),
            &CancelToken::new(),
            &Limits::cpu(),
            &mut |event| {
                seen.push(match event {
                    StreamEvent::Loading => "loading",
                    StreamEvent::Reading => "reading",
                    StreamEvent::Slow => "slow",
                    StreamEvent::Delta(_) => "text",
                })
            },
        )
        .unwrap();
        assert_eq!(result.reason, StopReason::Finished);
        assert_eq!(seen, ["loading", "reading", "text"]);
    }

    #[test]
    fn model_errors_are_returned() {
        let model = Arc::new(FakeChatModel::new("broken", 4096).failing("server crashed"));
        let result = stream_cancellable(
            model,
            messages(),
            GenParams::default(),
            &CancelToken::new(),
            &Limits::cpu(),
            &mut |_| {},
        );
        assert_eq!(result.unwrap_err(), "server crashed");
    }
}
