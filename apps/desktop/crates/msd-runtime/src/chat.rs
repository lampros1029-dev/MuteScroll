//! `ChatModel` on a supervised llama-server (`POST /v1/chat/completions`, `stream: true`).
//!
//! The server loads on the first question (lazy), streams server-sent events, and is cancelled
//! by closing the connection when `on_delta` returns false. After a cancel the supervisor checks
//! `/slots`; if the slot is still busy after 2 s the process is restarted (plan 4.6).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use msd_types::backend::{ChatMessage, ChatModel, GenOutcome, GenParams};
use serde::Serialize;

use crate::http;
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
        }
    }

    pub fn server(&self) -> &Arc<ManagedServer> {
        &self.server
    }

    /// Load the model and run a 2-token generation, so the first real question does not pay
    /// for Vulkan pipeline compilation (measured on the GTX 1660 SUPER: first answer after load
    /// 15 s to first token, the next one 0.4 s).
    pub fn warm_up(&self) -> Result<(), String> {
        let messages = [ChatMessage {
            role: msd_types::backend::ChatRole::User,
            content: "Hi".into(),
        }];
        let params = GenParams {
            max_tokens: 2,
            temperature: 0.0,
            stop: Vec::new(),
        };
        self.stream_measured(&messages, &params, &mut |_| true)
            .map(|_| ())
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

    /// Stream with measurements (the trait method calls this).
    pub fn stream_measured(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(GenOutcome, Timings), String> {
        let _one = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        let ep = self.server.ensure_running()?;
        let warm = self
            .warm_generation
            .lock()
            .map(|g| *g == ep.generation)
            .unwrap_or(false);
        let limits = if warm {
            Limits::for_gpu(ep.device.is_gpu())
        } else {
            Limits::for_gpu(ep.device.is_gpu()).cold()
        };
        let body = self.body(messages, params);
        let started = Instant::now();
        let req = http::Request::post("/v1/chat/completions", &body)
            .key(&ep.api_key)
            .sse()
            .timeout(limits.first_token);
        let mut resp = match http::send(ep.port, &req) {
            Ok(r) => r,
            Err(e) => {
                self.server.report_failure(ep.generation);
                return Err(format!("The answer engine did not respond: {e}"));
            }
        };
        if resp.status != 200 {
            let value = resp.json(1 << 20).unwrap_or_default();
            return Err(format!(
                "The answer engine refused the question (HTTP {}): {}",
                resp.status,
                http::error_message(&value)
            ));
        }
        let mut outcome = GenOutcome::default();
        let mut timings = Timings::default();
        let mut stream_error = None;
        loop {
            if started.elapsed() > limits.total {
                outcome.truncated = true;
                resp.abort();
                break;
            }
            let line = match resp.next_line() {
                Ok(Some(line)) => line,
                Ok(None) => break,
                Err(e) => {
                    stream_error = Some(if timings.ttft_ms.is_none() {
                        "The answer took too long to start on this PC.".to_string()
                    } else {
                        format!("The answer stream stopped: {e}")
                    });
                    resp.abort();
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
                // After the first token a stalled stream is detected sooner.
                resp.set_read_timeout(Some(Duration::from_secs(60)));
            }
            outcome.text.push_str(piece);
            if !on_delta(piece) {
                outcome.cancelled = true;
                resp.abort();
                break;
            }
        }
        drop(resp);
        timings.total_ms = started.elapsed().as_millis() as u64;
        if outcome.cancelled || outcome.truncated || stream_error.is_some() {
            timings.restarted_after_cancel = !self.confirm_idle(&ep, Duration::from_secs(2));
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
        self.stream_measured(messages, params, on_delta)
            .map(|(o, _)| o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
