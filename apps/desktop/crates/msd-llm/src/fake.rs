//! A scripted `ChatModel` for tests (this crate's and other lanes'). It streams a reply word by
//! word, records every prompt, honours `max_tokens`, stop strings and cancel (also before the
//! first piece, through `stream_until`), and can be slow or fail.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use msd_types::{ChatMessage, ChatModel, GenOutcome, GenParams};

type ReplyFn = Box<dyn Fn(&[ChatMessage]) -> String + Send + Sync>;

pub struct FakeChatModel {
    id: String,
    ctx: u32,
    replies: Mutex<VecDeque<String>>,
    fallback: Option<ReplyFn>,
    first_delay: Duration,
    piece_delay: Duration,
    fail: Option<String>,
    calls: Mutex<Vec<Vec<ChatMessage>>>,
    active: AtomicUsize,
    early_cancels: AtomicUsize,
}

/// Counts a running stream until it is dropped (also on early returns).
struct Active<'a>(&'a AtomicUsize);

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl FakeChatModel {
    pub fn new(id: &str, context_tokens: u32) -> Self {
        Self {
            id: id.to_string(),
            ctx: context_tokens,
            replies: Mutex::new(VecDeque::new()),
            fallback: None,
            first_delay: Duration::ZERO,
            piece_delay: Duration::ZERO,
            fail: None,
            calls: Mutex::new(Vec::new()),
            active: AtomicUsize::new(0),
            early_cancels: AtomicUsize::new(0),
        }
    }

    /// Replies used in order, one per `stream` call.
    pub fn with_replies<I, S>(self, replies: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        if let Ok(mut queue) = self.replies.lock() {
            queue.extend(replies.into_iter().map(Into::into));
        }
        self
    }

    /// Reply computed from the prompt once the scripted replies run out.
    pub fn with_reply_fn(
        mut self,
        reply: impl Fn(&[ChatMessage]) -> String + Send + Sync + 'static,
    ) -> Self {
        self.fallback = Some(Box::new(reply));
        self
    }

    /// Time before the first piece (prompt processing). `stream` does not see a cancel during
    /// it; `stream_until` checks its flag every 10 ms, like the runtime's client.
    pub fn with_first_delay(mut self, delay: Duration) -> Self {
        self.first_delay = delay;
        self
    }

    pub fn with_piece_delay(mut self, delay: Duration) -> Self {
        self.piece_delay = delay;
        self
    }

    pub fn failing(mut self, message: &str) -> Self {
        self.fail = Some(message.to_string());
        self
    }

    /// Every prompt the model received, oldest first.
    pub fn calls(&self) -> Vec<Vec<ChatMessage>> {
        self.calls
            .lock()
            .map(|calls| calls.clone())
            .unwrap_or_default()
    }

    pub fn call_count(&self) -> usize {
        self.calls.lock().map(|calls| calls.len()).unwrap_or(0)
    }

    /// Streams still running (0 once a cancelled stream has returned).
    pub fn active_streams(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    /// Streams stopped through `stream_until` before their first piece.
    pub fn cancelled_before_first_piece(&self) -> usize {
        self.early_cancels.load(Ordering::SeqCst)
    }

    fn run(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        cancelled: &dyn Fn() -> bool,
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<GenOutcome, String> {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push(messages.to_vec());
        }
        if let Some(message) = &self.fail {
            return Err(message.clone());
        }
        self.active.fetch_add(1, Ordering::SeqCst);
        let _active = Active(&self.active);
        let reply = self
            .replies
            .lock()
            .ok()
            .and_then(|mut queue| queue.pop_front())
            .or_else(|| self.fallback.as_ref().map(|reply| reply(messages)))
            .unwrap_or_default();
        // Like llama-server: generation ends before the first stop string, which is not sent.
        let cut = params
            .stop
            .iter()
            .filter(|stop| !stop.is_empty())
            .filter_map(|stop| reply.find(stop.as_str()))
            .min();
        let reply = match cut {
            Some(at) => reply[..at].to_string(),
            None => reply,
        };
        let mut outcome = GenOutcome {
            prompt_tokens: Some(messages.iter().map(|m| estimate_tokens(&m.content)).sum()),
            ..GenOutcome::default()
        };
        let prompt_done = std::time::Instant::now() + self.first_delay;
        while std::time::Instant::now() < prompt_done {
            if cancelled() {
                self.early_cancels.fetch_add(1, Ordering::SeqCst);
                outcome.cancelled = true;
                outcome.completion_tokens = Some(0);
                return Ok(outcome);
            }
            std::thread::sleep(Duration::from_millis(10).min(self.first_delay));
        }
        let mut produced = 0u32;
        for piece in reply.split_inclusive(' ') {
            if produced >= params.max_tokens {
                outcome.truncated = true;
                break;
            }
            if !self.piece_delay.is_zero() {
                std::thread::sleep(self.piece_delay);
            }
            if cancelled() || !on_delta(piece) {
                outcome.cancelled = true;
                break;
            }
            outcome.text.push_str(piece);
            produced += 1;
        }
        outcome.completion_tokens = Some(produced);
        Ok(outcome)
    }
}

/// About 4 characters per token, like the plan's English estimate.
pub fn estimate_tokens(text: &str) -> u32 {
    (text.chars().count() as u32).div_ceil(4)
}

impl ChatModel for FakeChatModel {
    fn model_id(&self) -> String {
        self.id.clone()
    }

    fn context_tokens(&self) -> u32 {
        self.ctx
    }

    fn count_tokens(&self, text: &str) -> u32 {
        estimate_tokens(text)
    }

    fn stream(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<GenOutcome, String> {
        // Plain `stream` has no cancel hook: Stop is seen only through `on_delta`.
        self.run(messages, params, &|| false, on_delta)
    }

    fn stream_until(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        cancelled: &dyn Fn() -> bool,
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<GenOutcome, String> {
        self.run(messages, params, cancelled, on_delta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use msd_types::ChatRole;

    #[test]
    fn scripted_replies_stream_and_stop() {
        let model = FakeChatModel::new("fake", 4096).with_replies(["one two three"]);
        let messages = vec![ChatMessage {
            role: ChatRole::User,
            content: "q".into(),
        }];
        let mut pieces = Vec::new();
        let outcome = model
            .stream(&messages, &GenParams::default(), &mut |piece| {
                pieces.push(piece.to_string());
                pieces.len() < 2
            })
            .unwrap();
        assert!(outcome.cancelled);
        assert_eq!(outcome.text, "one ");
        assert_eq!(model.call_count(), 1);
        let params = GenParams {
            max_tokens: 2,
            ..GenParams::default()
        };
        let model = model.with_reply_fn(|_| "a b c d".into());
        let outcome = model.stream(&messages, &params, &mut |_| true).unwrap();
        assert!(outcome.truncated);
        assert_eq!(outcome.text, "a b ");
    }

    #[test]
    fn stop_strings_end_the_reply_before_them_like_the_server() {
        let model = FakeChatModel::new("fake", 4096)
            .with_replies(["It lasts 14 days [1]. STOP here and more.", "STOP at once."]);
        let messages = vec![ChatMessage {
            role: ChatRole::User,
            content: "q".into(),
        }];
        let params = GenParams {
            stop: vec!["never".into(), "STOP".into()],
            ..GenParams::default()
        };
        let mut streamed = String::new();
        let outcome = model
            .stream(&messages, &params, &mut |piece| {
                streamed.push_str(piece);
                true
            })
            .unwrap();
        assert_eq!(outcome.text, "It lasts 14 days [1]. ");
        assert_eq!(streamed, outcome.text);
        assert!(!outcome.truncated && !outcome.cancelled);
        let outcome = model.stream(&messages, &params, &mut |_| true).unwrap();
        assert_eq!(outcome.text, "");
    }
}
