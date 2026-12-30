//! `ChatModel` on a supervised llama-server (`POST /v1/chat/completions`, `stream: true`).
//!
//! The server loads on the first question (lazy), streams server-sent events, and is cancelled
//! by closing the connection when `on_delta` returns false or, through
//! [`ChatModel::stream_until`], when the caller's cancel flag is set: that also works before the
//! first token, while llama-server still processes the prompt. After a cancel the supervisor
//! checks `/slots`; if the slot is still busy after 2 s the process is restarted (plan 4.6).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use msd_types::backend::{ChatMessage, ChatModel, GenOutcome, GenParams};
use serde::Serialize;

use crate::http;
use crate::launch::Device;
use crate::supervisor::{Endpoint, ManagedServer};

/// Measured numbers for one generation.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Timings {
    /// Request sent → first text piece.
    pub ttft_ms: Option<u64>,
    pub total_ms: u64,
    /// From the server's `timings` block when present.
    pub prompt_tokens: Option<u32>,
    pub prompt_per_second: Option<f64>,
    pub predicted_tokens: Option<u32>,
    pub predicted_per_second: Option<f64>,
    /// The slot was busy 2 s after a cancel and the process was restarted.
    pub restarted_after_cancel: bool,
}

#[derive(Debug, Clone)]
pub struct Limits {
    pub first_token: Duration,
    pub total: Duration,
}

/// Error text when no token arrived within the first-token limit.
const TOO_SLOW: &str = "The answer took too long to start on this PC.";

/// Plan 4.6: a slot still busy this long after Stop restarts the process.
const IDLE_AFTER_STOP: Duration = Duration::from_secs(2);

/// Upper bound for the slot to free after a stop while the prompt is still being read.
const IDLE_WHILE_READING_MAX: Duration = Duration::from_secs(30);

/// Prompt speed assumed before one is measured on a device (prompt tokens per second). Low on
/// purpose: a low guess only waits longer for the slot, a high one restarts the server.
const GUESS_GPU_PROMPT_TPS: f64 = 300.0;
const GUESS_CPU_PROMPT_TPS: f64 = 30.0;

/// Prompts shorter than this do not update the measured prompt speed (fixed costs dominate).
const MIN_MEASURED_PROMPT: u32 = 64;

/// Last measured prompt speed per device (prompt tokens per second).
#[derive(Debug, Clone, Copy, Default)]
struct PromptSpeed {
    cpu: Option<f64>,
    gpu: Option<f64>,
}

impl PromptSpeed {
    fn slot(&mut self, device: &Device) -> &mut Option<f64> {
        if device.is_gpu() {
            &mut self.gpu
        } else {
            &mut self.cpu
        }
    }
}

/// After the first token, a stream with no new text for this long is treated as stalled.
const STALL_AFTER_FIRST_TOKEN: Duration = Duration::from_secs(60);

/// First-token limit for the first generation after a (re)load. On a GPU that generation
/// compiles the Vulkan pipelines: 12–15 s on the GTX 1660 SUPER when the PC is idle, and more
/// than 30 s (the plan's GPU limit) while other work keeps the PC busy (measured 24 Dec 2026).
pub const COLD_FIRST_TOKEN: Duration = Duration::from_secs(180);

impl Limits {
    /// Plan 4.6: TTFT 90 s on CPU / 30 s on GPU, total 300 s / 120 s.
    pub fn for_gpu(gpu: bool) -> Self {
        if gpu {
            Self {
                first_token: Duration::from_secs(30),
                total: Duration::from_secs(120),
            }
        } else {
            Self {
                first_token: Duration::from_secs(90),
                total: Duration::from_secs(300),
            }
        }
    }

    /// The same limits for the first generation after a load: the extra first-token time is
    /// added to the total as well.
    pub fn cold(self) -> Self {
        let extra = COLD_FIRST_TOKEN.saturating_sub(self.first_token);
        Self {
            first_token: self.first_token + extra,
            total: self.total + extra,
        }
    }
}

pub struct LlamaChat {
    server: Arc<ManagedServer>,
    model_id: String,
    ctx: u32,
    /// One generation at a time; a second question waits ("queued").
    busy: Mutex<()>,
    last: Mutex<Timings>,
    /// Server generation that has produced a token (0: none yet). A new generation means a
    /// fresh load, so its first request gets [`Limits::cold`].
    warm_generation: Mutex<u64>,
    /// Extra sampling fields (fixed seed, greedy) for benchmarks and evals.
    pub overrides: Mutex<Option<serde_json::Value>>,
    /// Measured prompt speed per device, for the slot-free window after a Stop.
    prompt_speed: Mutex<PromptSpeed>,
    /// Questions that wait for the model or run on it now (warm-ups and benchmarks not counted).
    asked: AtomicUsize,
    /// The start-up benchmark holds the memory: a question waits until it has given way.
    measuring: AtomicBool,
}

/// Counts one question from its arrival to its end.
struct Asked<'a>(&'a AtomicUsize);

impl<'a> Asked<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl LlamaChat {
    pub fn new(server: Arc<ManagedServer>, model_id: impl Into<String>, ctx: u32) -> Self {
        Self {
            server,
            model_id: model_id.into(),
            ctx,
            busy: Mutex::new(()),
            last: Mutex::new(Timings::default()),
            warm_generation: Mutex::new(0),
            overrides: Mutex::new(None),
            prompt_speed: Mutex::new(PromptSpeed::default()),
            asked: AtomicUsize::new(0),
            measuring: AtomicBool::new(false),
        }
    }

    /// Someone asked something and has no complete answer yet. The start-up benchmark ends then:
    /// it loads the same model a second time, and both loads together took the first question
    /// past its time limit on a PC with little free memory (30 Dec 2026).
    pub fn is_asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst) > 0
    }

    /// While the start-up benchmark runs, a question waits before it loads the model.
    pub fn set_measuring(&self, on: bool) {
        self.measuring.store(on, Ordering::SeqCst);
    }

    /// Waits for the benchmark to give way; `false` when the question was stopped meanwhile.
    fn wait_measured(&self, cancelled: &dyn Fn() -> bool) -> bool {
        while self.measuring.load(Ordering::SeqCst) {
            if cancelled() {
                return false;
            }
            std::thread::sleep(http::CANCEL_POLL);
        }
        true
    }

    /// Start from a known prompt speed for `device` (for example the stored benchmark), until
    /// this session measures one.
    pub fn seed_prompt_speed(&self, device: &Device, tokens_per_second: f64) {
        if tokens_per_second.is_finite() && tokens_per_second > 1.0 {
            if let Ok(mut speed) = self.prompt_speed.lock() {
                let slot = speed.slot(device);
                if slot.is_none() {
                    *slot = Some(tokens_per_second);
                }
            }
        }
    }

    /// The prompt speed the slot-free window uses for `device`.
    pub fn prompt_speed(&self, device: &Device) -> f64 {
        let measured = self
            .prompt_speed
            .lock()
            .ok()
            .and_then(|mut s| *s.slot(device))
            .filter(|tps| tps.is_finite() && *tps > 1.0);
        measured.unwrap_or(if device.is_gpu() {
            GUESS_GPU_PROMPT_TPS
        } else {
            GUESS_CPU_PROMPT_TPS
        })
    }

    pub fn server(&self) -> &Arc<ManagedServer> {
        &self.server
    }

    /// Load the model and run a 2-token generation, so the first real question does not pay
    /// for Vulkan pipeline compilation (measured on the GTX 1660 SUPER: first answer after load
    /// 15 s to first token, the next one 0.4 s).
    pub fn warm_up(&self) -> Result<(), String> {
        self.warm_up_until(&|| false).map(|_| ())
    }

    /// [`LlamaChat::warm_up`] that ends when `cancelled` says so: `Ok(false)`.
    pub fn warm_up_until(&self, cancelled: &dyn Fn() -> bool) -> Result<bool, String> {
        let messages = [ChatMessage {
            role: msd_types::backend::ChatRole::User,
            content: "Hi".into(),
        }];
        let params = GenParams {
            max_tokens: 2,
            temperature: 0.0,
            stop: Vec::new(),
        };
        self.stream_measured_until(&messages, &params, cancelled, &mut |_| true)
            .map(|(outcome, _)| !outcome.cancelled)
    }

    /// True when the running server already produced a token since its last load.
    pub fn is_warm(&self) -> bool {
        let generation = self.warm_generation.lock().map(|g| *g).unwrap_or(0);
        generation != 0 && self.server.is_running() && self.server.generation() == generation
    }

    /// Timings of the last finished generation.
    pub fn last_timings(&self) -> Timings {
        self.last.lock().map(|t| t.clone()).unwrap_or_default()
    }

    fn body(&self, messages: &[ChatMessage], params: &GenParams) -> serde_json::Value {
        let mut body = serde_json::json!({
            "model": self.model_id,
            "messages": messages,
            "stream": true,
            "stream_options": {"include_usage": true},
            "max_tokens": params.max_tokens,
            "temperature": params.temperature,
            "top_p": 0.9,
            "min_p": 0.05,
            "repeat_penalty": 1.05,
            "cache_prompt": true,
            "chat_template_kwargs": {"enable_thinking": false},
        });
        if !params.stop.is_empty() {
            body["stop"] = serde_json::json!(params.stop);
        }
        if let Some(extra) = self.overrides.lock().ok().and_then(|o| o.clone()) {
            if let (Some(obj), Some(add)) = (body.as_object_mut(), extra.as_object()) {
                for (k, v) in add {
                    obj.insert(k.clone(), v.clone());
                }
            }
        }
        body
    }

    /// Stream with measurements (the benchmark calls this). It cannot be stopped before the
    /// first token; see [`LlamaChat::stream_measured_until`].
    pub fn stream_measured(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(GenOutcome, Timings), String> {
        self.stream_measured_until(messages, params, &|| false, on_delta)
    }

    /// Stream with measurements; `cancelled` is polled every [`http::CANCEL_POLL`] while this
    /// waits: for an earlier generation, for the response head and for every line. On cancel
    /// the connection closes (llama-server drops the request, also during prompt processing),
    /// the outcome is `cancelled`, and the slot must go idle within 2 s or the process restarts.
    pub fn stream_measured_until(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        cancelled: &dyn Fn() -> bool,
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(GenOutcome, Timings), String> {
        self.stream_measured_started(messages, params, cancelled, &mut |_| {}, on_delta)
    }

    /// [`LlamaChat::stream_measured_until`] that calls `on_started` right before the request is
    /// sent: after the wait for an earlier generation (the start-up warm-up) and the model load.
    /// It gets the extra first-token time of a freshly loaded model ([`Limits::cold`]).
    pub fn stream_measured_started(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        cancelled: &dyn Fn() -> bool,
        on_started: &mut dyn FnMut(Duration),
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(GenOutcome, Timings), String> {
        let started = Instant::now();
        let Some(_one) = self.wait_turn(cancelled) else {
            return Ok(self.finish_cancelled_early(started));
        };
        // Stop works while the model loads too; the load goes on for the next question.
        let Some(ep) = self.server.ensure_running_until(cancelled)? else {
            return Ok(self.finish_cancelled_early(started));
        };
        if cancelled() {
            return Ok(self.finish_cancelled_early(started));
        }
        let warm = self
            .warm_generation
            .lock()
            .map(|g| *g == ep.generation)
            .unwrap_or(false);
        let usual = Limits::for_gpu(ep.device.is_gpu());
        let limits = if warm {
            usual.clone()
        } else {
            usual.clone().cold()
        };
        let body = self.body(messages, params);
        // The limits count from the request, not from a model load or a wait for the slot.
        on_started(limits.first_token.saturating_sub(usual.first_token));
        let started = Instant::now();
        let first_token_by = started + limits.first_token.min(limits.total);
        let total_by = started + limits.total;
        let req = http::Request::post("/v1/chat/completions", &body)
            .key(&ep.api_key)
            .sse()
            .timeout(limits.first_token);
        let mut outcome = GenOutcome::default();
        let mut timings = Timings::default();
        let mut stream_error = None;
        let sent = http::send_until(ep.port, &req, cancelled);
        let mut resp = match sent {
            Ok(Some(r)) => Some(r),
            Ok(None) => {
                outcome.cancelled = true;
                None
            }
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                stream_error = Some(TOO_SLOW.to_string());
                None
            }
            Err(e) => {
                self.server.report_failure(ep.generation);
                return Err(format!("The answer engine did not respond: {e}"));
            }
        };
        if let Some(r) = resp.as_mut() {
            if r.status != 200 {
                let value = r.json(1 << 20).unwrap_or_default();
                return Err(format!(
                    "The answer engine refused the question (HTTP {}): {}",
                    r.status,
                    http::error_message(&value)
                ));
            }
        }
        while let Some(r) = resp.as_mut() {
            let deadline = if timings.ttft_ms.is_none() {
                first_token_by
            } else {
                // After the first token a stalled stream is detected sooner.
                total_by.min(Instant::now() + STALL_AFTER_FIRST_TOKEN)
            };
            match r.wait_readable(deadline, cancelled) {
                Ok(http::Wait::Ready) => {}
                Ok(http::Wait::Cancelled) => {
                    outcome.cancelled = true;
                    r.abort();
                    break;
                }
                Ok(http::Wait::TimedOut) => {
                    if timings.ttft_ms.is_none() {
                        stream_error = Some(TOO_SLOW.to_string());
                    } else if Instant::now() >= total_by {
                        outcome.truncated = true;
                    } else {
                        stream_error = Some("The answer stream stopped: no text for 60 s".into());
                    }
                    r.abort();
                    break;
                }
                Err(e) => {
                    stream_error = Some(format!("The answer stream stopped: {e}"));
                    r.abort();
                    break;
                }
            }
            if started.elapsed() > limits.total {
                outcome.truncated = true;
                r.abort();
                break;
            }
            let line = match r.next_line() {
                Ok(Some(line)) => line,
                Ok(None) => break,
                Err(e) => {
                    stream_error = Some(if timings.ttft_ms.is_none() {
                        TOO_SLOW.to_string()
                    } else {
                        format!("The answer stream stopped: {e}")
                    });
                    r.abort();
                    break;
                }
            };
            let Some(payload) = line.strip_prefix("data:") else {
                continue;
            };
            let payload = payload.trim();
            if payload == "[DONE]" {
                break;
            }
            let Ok(event) = serde_json::from_str::<serde_json::Value>(payload) else {
                continue;
            };
            if let Some(err) = event.get("error") {
                stream_error = Some(format!(
                    "The answer engine reported an error: {}",
                    http::error_message(&serde_json::json!({ "error": err }))
                ));
                break;
            }
            read_usage(&event, &mut outcome, &mut timings);
            let choice = event.pointer("/choices/0");
            if let Some(reason) = choice
                .and_then(|c| c.get("finish_reason"))
                .and_then(|r| r.as_str())
            {
                if reason == "length" {
                    outcome.truncated = true;
                }
            }
            let piece = choice
                .and_then(|c| c.pointer("/delta/content"))
                .and_then(|c| c.as_str())
                .unwrap_or("");
            if piece.is_empty() {
                continue;
            }
            if timings.ttft_ms.is_none() {
                timings.ttft_ms = Some(started.elapsed().as_millis() as u64);
                if let Ok(mut g) = self.warm_generation.lock() {
                    *g = ep.generation;
                }
                r.set_read_timeout(Some(STALL_AFTER_FIRST_TOKEN));
            }
            outcome.text.push_str(piece);
            if cancelled() || !on_delta(piece) {
                outcome.cancelled = true;
                r.abort();
                break;
            }
        }
        drop(resp);
        timings.total_ms = started.elapsed().as_millis() as u64;
        if let (Some(tps), Some(n)) = (timings.prompt_per_second, timings.prompt_tokens) {
            if n >= MIN_MEASURED_PROMPT && tps.is_finite() && tps > 1.0 {
                if let Ok(mut speed) = self.prompt_speed.lock() {
                    *speed.slot(&ep.device) = Some(tps);
                }
            }
        }
        if outcome.cancelled || outcome.truncated || stream_error.is_some() {
            let within = if timings.ttft_ms.is_none() {
                self.idle_window_while_reading(&ep, messages)
            } else {
                IDLE_AFTER_STOP
            };
            timings.restarted_after_cancel = !self.confirm_idle(&ep, within);
        }
        self.server.touch();
        if let Ok(mut last) = self.last.lock() {
            *last = timings.clone();
        }
        match stream_error {
            Some(e) if outcome.text.is_empty() => Err(e),
            _ => Ok((outcome, timings)),
        }
    }

    /// One generation at a time: wait for the running one, checking `cancelled` meanwhile
    /// (the first-start warm-up can hold the slot while the model loads).
    fn wait_turn(&self, cancelled: &dyn Fn() -> bool) -> Option<std::sync::MutexGuard<'_, ()>> {
        loop {
            match self.busy.try_lock() {
                Ok(guard) => return Some(guard),
                Err(std::sync::TryLockError::Poisoned(p)) => return Some(p.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) => {}
            }
            if cancelled() {
                return None;
            }
            std::thread::sleep(http::CANCEL_POLL);
        }
    }

    /// Stopped before a request was sent: nothing to free on the server.
    fn finish_cancelled_early(&self, started: Instant) -> (GenOutcome, Timings) {
        let timings = Timings {
            total_ms: started.elapsed().as_millis() as u64,
            ..Timings::default()
        };
        if let Ok(mut last) = self.last.lock() {
            *last = timings.clone();
        }
        (
            GenOutcome {
                cancelled: true,
                ..GenOutcome::default()
            },
            timings,
        )
    }

    /// How long the slot may stay busy after a stop before the first token. llama-server notices
    /// the closed connection at its next poll (about 1 s) and drops the prompt after the logical
    /// batch it is reading (`ep.batch`: 2,048 tokens on a GPU, 128 to 512 on the processor), so this is
    /// [`IDLE_AFTER_STOP`] plus one batch at this device's measured prompt speed, at most
    /// [`IDLE_WHILE_READING_MAX`]. Measured on the GTX 1660 SUPER: a 5,901-token prompt stopped
    /// after 300 ms freed its slot after 1.9 s. Waiting is far cheaper than a restart, which
    /// reloads the model.
    fn idle_window_while_reading(&self, ep: &Endpoint, messages: &[ChatMessage]) -> Duration {
        // The chat template adds a few tokens per message.
        let prompt_tokens = messages
            .iter()
            .map(|m| estimate_tokens(&m.content) + 8)
            .sum::<u32>()
            .min(ep.batch.max(1));
        let per_second = self.prompt_speed(&ep.device);
        let batch = Duration::from_secs_f64(f64::from(prompt_tokens) / per_second);
        (IDLE_AFTER_STOP + batch).min(IDLE_WHILE_READING_MAX)
    }

    /// The slot-free window for a stop before the first token (tests and measurements).
    pub fn stop_window(&self, ep: &Endpoint, messages: &[ChatMessage]) -> Duration {
        self.idle_window_while_reading(ep, messages)
    }

    /// Wait up to `within` for the slot to go idle; restart the process if it does not.
    /// Returns true when the slot freed by itself.
    fn confirm_idle(&self, ep: &Endpoint, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        loop {
            match slots_busy(ep) {
                Some(false) => return true,
                Some(true) | None if Instant::now() >= deadline => {
                    self.server.restart();
                    return false;
                }
                _ => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

fn slots_busy(ep: &Endpoint) -> Option<bool> {
    let req = http::Request::get("/slots")
        .key(&ep.api_key)
        .timeout(Duration::from_secs(2));
    let mut resp = http::send(ep.port, &req).ok()?;
    if resp.status != 200 {
        return None;
    }
    let value = resp.json(4 << 20).ok()?;
    let slots = value.as_array()?;
    Some(slots.iter().any(|s| {
        s.get("is_processing")
            .and_then(|p| p.as_bool())
            .unwrap_or(false)
    }))
}

fn read_usage(event: &serde_json::Value, outcome: &mut GenOutcome, timings: &mut Timings) {
    if let Some(usage) = event.get("usage").filter(|u| u.is_object()) {
        outcome.prompt_tokens = usage
            .get("prompt_tokens")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32);
        outcome.completion_tokens = usage
            .get("completion_tokens")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32);
    }
    if let Some(t) = event.get("timings").filter(|t| t.is_object()) {
        timings.prompt_tokens = t.get("prompt_n").and_then(|v| v.as_u64()).map(|v| v as u32);
        timings.prompt_per_second = t.get("prompt_per_second").and_then(|v| v.as_f64());
        timings.predicted_tokens = t
            .get("predicted_n")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32);
        timings.predicted_per_second = t.get("predicted_per_second").and_then(|v| v.as_f64());
    }
}

/// Token estimate when the server is not running: about 2.5 characters per token covers Greek
/// (≈ 1.7× English) without loading the model just to count.
pub fn estimate_tokens(text: &str) -> u32 {
    (text.chars().count() as f64 / 2.5).ceil() as u32
}

impl ChatModel for LlamaChat {
    fn model_id(&self) -> String {
        self.model_id.clone()
    }

    fn context_tokens(&self) -> u32 {
        self.ctx
    }

    fn count_tokens(&self, text: &str) -> u32 {
        if !self.server.is_running() {
            return estimate_tokens(text);
        }
        let Ok(ep) = self.server.ensure_running() else {
            return estimate_tokens(text);
        };
        let body = serde_json::json!({"content": text, "add_special": false});
        match http::post_json(
            ep.port,
            &ep.api_key,
            "/tokenize",
            &body,
            Duration::from_secs(10),
        ) {
            Ok(v) => v
                .get("tokens")
                .and_then(|t| t.as_array())
                .map(|t| t.len() as u32)
                .unwrap_or_else(|| estimate_tokens(text)),
            Err(_) => estimate_tokens(text),
        }
    }

    fn stream(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<GenOutcome, String> {
        self.stream_until(messages, params, &|| false, on_delta)
    }

    fn stream_until(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        cancelled: &dyn Fn() -> bool,
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<GenOutcome, String> {
        self.stream_until_started(messages, params, cancelled, &mut |_| {}, on_delta)
    }

    fn stream_until_started(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        cancelled: &dyn Fn() -> bool,
        on_started: &mut dyn FnMut(Duration),
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<GenOutcome, String> {
        let _asked = Asked::new(&self.asked);
        if !self.wait_measured(cancelled) {
            return Ok(self.finish_cancelled_early(Instant::now()).0);
        }
        self.stream_measured_started(messages, params, cancelled, on_started, on_delta)
            .map(|(o, _)| o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::{Device, ServerRole};
    use crate::supervisor::ServerConfig;

    fn idle_chat() -> LlamaChat {
        let dir = std::env::temp_dir().join("msd-chat-idle-window");
        let server = ManagedServer::new(ServerConfig {
            role: ServerRole::Chat,
            exe: dir.join("llama-server.exe"),
            model: dir.join("m.gguf"),
            logs_dir: dir.join("logs"),
            ctx: 8192,
            threads: 2,
            preferred: Device::Cpu,
            gpu_name: None,
            pooling: None,
            model_mb: 1,
            health_timeout: Duration::from_secs(1),
            background: false,
        });
        LlamaChat::new(server, "m", 8192)
    }

    fn endpoint(device: Device) -> Endpoint {
        let batch = crate::launch::chat_batch(ServerRole::Chat, &device)
            .unwrap_or(crate::launch::DEFAULT_BATCH);
        Endpoint {
            port: 1,
            api_key: String::new(),
            generation: 1,
            device,
            batch,
        }
    }

    fn user(text: String) -> Vec<ChatMessage> {
        vec![ChatMessage {
            role: msd_types::backend::ChatRole::User,
            content: text,
        }]
    }

    #[test]
    fn a_stop_while_reading_waits_one_prompt_batch_for_the_slot() {
        let chat = idle_chat();
        let gpu = endpoint(Device::Gpu("Vulkan0".into()));
        let cpu = endpoint(Device::Cpu);
        let long = user("word ".repeat(6000));
        let short = user("Budget?".into());
        // No measurement yet: 300 prompt tokens/s on a GPU, one 2,048-token batch at most.
        let w = chat.idle_window_while_reading(&gpu, &long);
        assert!(
            (w.as_secs_f64() - (2.0 + 2048.0 / 300.0)).abs() < 0.01,
            "{w:?}"
        );
        let w = chat.idle_window_while_reading(&cpu, &short);
        assert!(w < Duration::from_secs(3), "{w:?}");
        // The processor reads 256-token batches: even the low 30 tokens/s guess stays inside the
        // 30 s limit, so a Stop never restarts the server just because the PC is slow.
        let w = chat.idle_window_while_reading(&cpu, &long);
        assert!(
            (w.as_secs_f64() - (2.0 + 256.0 / 30.0)).abs() < 0.01,
            "{w:?}"
        );
        assert!(w < IDLE_WHILE_READING_MAX);
        // A 2,048-token batch at that speed would need the cap.
        let mut big = endpoint(Device::Cpu);
        big.batch = 2048;
        assert_eq!(
            chat.idle_window_while_reading(&big, &long),
            IDLE_WHILE_READING_MAX
        );
        // The measured speed of each device is used once there is one; the other device keeps
        // its own.
        chat.prompt_speed.lock().unwrap().gpu = Some(750.0);
        let w = chat.idle_window_while_reading(&gpu, &long);
        assert!(
            (w.as_secs_f64() - (2.0 + 2048.0 / 750.0)).abs() < 0.01,
            "{w:?}"
        );
        let w = chat.idle_window_while_reading(&cpu, &long);
        assert!((w.as_secs_f64() - (2.0 + 256.0 / 30.0)).abs() < 0.01);
        // A seed (the stored benchmark) counts until a measurement replaces it.
        chat.seed_prompt_speed(&Device::Cpu, 120.0);
        assert_eq!(chat.prompt_speed(&Device::Cpu), 120.0);
        chat.seed_prompt_speed(&Device::Cpu, 5.0);
        assert_eq!(
            chat.prompt_speed(&Device::Cpu),
            120.0,
            "a seed never replaces"
        );
        chat.seed_prompt_speed(&Device::Gpu("Vulkan0".into()), f64::NAN);
        assert_eq!(chat.prompt_speed(&Device::Gpu("Vulkan0".into())), 750.0);
    }

    #[test]
    fn the_next_start_on_the_processor_uses_the_batch_its_speed_allows() {
        let chat = idle_chat();
        let server = chat.server();
        let gpu = Device::Gpu("Vulkan0".into());
        assert_eq!(
            server.batch_for(&Device::Cpu),
            Some(crate::launch::CPU_CHAT_BATCH)
        );
        assert_eq!(
            server.batch_for(&gpu),
            None,
            "the GPU keeps llama-server's default"
        );
        server.set_cpu_chat_batch(Some(crate::launch::cpu_chat_batch_for(176.7)));
        assert_eq!(server.batch_for(&Device::Cpu), Some(256));
        server.set_cpu_chat_batch(Some(128));
        assert_eq!(server.batch_for(&Device::Cpu), Some(128));
        assert_eq!(server.batch_for(&gpu), None);
        server.set_batch_override(Some(1024));
        assert_eq!(
            server.batch_for(&Device::Cpu),
            Some(1024),
            "a measurement override wins"
        );
        server.set_batch_override(None);
        assert_eq!(server.batch_for(&Device::Cpu), Some(128));
    }

    #[test]
    fn usage_and_timings_are_read() {
        let mut o = GenOutcome::default();
        let mut t = Timings::default();
        let event = serde_json::json!({
            "choices": [],
            "usage": {"prompt_tokens": 120, "completion_tokens": 33},
            "timings": {"prompt_n": 120, "prompt_per_second": 410.5, "predicted_n": 33, "predicted_per_second": 41.2}
        });
        read_usage(&event, &mut o, &mut t);
        assert_eq!(o.prompt_tokens, Some(120));
        assert_eq!(o.completion_tokens, Some(33));
        assert_eq!(t.predicted_per_second, Some(41.2));
        assert_eq!(estimate_tokens("abcde"), 2);
        assert_eq!(Limits::for_gpu(true).first_token, Duration::from_secs(30));
        assert_eq!(Limits::for_gpu(false).total, Duration::from_secs(300));
        let cold = Limits::for_gpu(true).cold();
        assert_eq!(cold.first_token, COLD_FIRST_TOKEN);
        assert_eq!(cold.total, Duration::from_secs(120 + 150));
        let cold_cpu = Limits::for_gpu(false).cold();
        assert_eq!(cold_cpu.first_token, COLD_FIRST_TOKEN);
        assert_eq!(cold_cpu.total, Duration::from_secs(300 + 90));
    }
}
