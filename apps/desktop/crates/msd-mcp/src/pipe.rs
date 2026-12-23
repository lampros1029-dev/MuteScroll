//! Named-pipe MCP host stubs. Live Windows pipe I/O lands with the signed Tauri build.
//! Framing matches stdio: one JSON-RPC object per line.

use crate::tools::SERVER_KEY;

pub const PIPE_PREFIX: &str = r"\\.\pipe\mutescroll-desktop-";
pub const MAX_FRAME_BYTES: usize = 1_048_576;

#[derive(Debug, Default)]
pub struct FrameBuffer {
    pending: Vec<u8>,
}

impl FrameBuffer {
    pub fn new() -> Self {
        Self {
            pending: Vec::new(),
        }
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>, String> {
        if self.pending.len().saturating_add(chunk.len()) > MAX_FRAME_BYTES.saturating_mul(2) {
            self.pending.clear();
            return Err("A named-pipe frame exceeded the size limit.".to_string());
        }
        self.pending.extend_from_slice(chunk);
        let mut frames = Vec::new();
        while let Some(index) = self.pending.iter().position(|byte| *byte == b'\n') {
            let mut line: Vec<u8> = self.pending.drain(..=index).collect();
            if line.last() == Some(&b'\n') {
                line.pop();
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.len() > MAX_FRAME_BYTES {
                self.pending.clear();
                return Err("A named-pipe frame exceeded the size limit.".to_string());
            }
            if line.is_empty() {
                continue;
            }
            let text = String::from_utf8(line)
                .map_err(|_| "A named-pipe frame was not UTF-8.".to_string())?;
            frames.push(text);
        }
        if self.pending.len() > MAX_FRAME_BYTES {
            self.pending.clear();
            return Err("A named-pipe frame exceeded the size limit.".to_string());
        }
        Ok(frames)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostState {
    Idle,
    Listening,
    Connected,
}

pub fn pipe_name(user_sid_sha256_prefix: &str) -> String {
    let prefix: String = user_sid_sha256_prefix.chars().take(12).collect();
    format!("{PIPE_PREFIX}{prefix}")
}

pub fn host_ready(state: HostState) -> bool {
    matches!(state, HostState::Listening | HostState::Connected)
}

pub fn preamble_line() -> String {
    format!(r#"{{"mutescroll":"desktop","server":"{SERVER_KEY}"}}"#)
}

pub fn accept_preamble(line: &str) -> bool {
    line.contains(SERVER_KEY)
}

pub fn ndjson_frame(payload: &str) -> String {
    let trimmed = payload.trim_end_matches(['\r', '\n']);
    format!("{trimmed}\n")
}

pub fn parse_ndjson_line(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

pub fn split_frames(buffer: &str) -> Vec<&str> {
    buffer.split('\n').filter_map(parse_ndjson_line).collect()
}

pub fn encode_frame(payload: &str) -> String {
    let trimmed = payload.trim_end_matches(['\r', '\n']);
    format!("{trimmed}\n")
}

pub fn decode_frame(buffer: &str) -> Option<(String, String)> {
    let newline = buffer.find('\n')?;
    let line = buffer[..newline].trim_end_matches('\r').to_string();
    let rest = buffer[newline + 1..].to_string();
    Some((line, rest))
}

pub fn frame_ready(buffer: &str) -> bool {
    buffer.contains('\n')
}

/// Opens a live named pipe when the host is listening. Tests that need a
/// running desktop process stay ignored until that process can start.
pub fn live_pipe_available(user_sid_sha256_prefix: &str) -> bool {
    let name = pipe_name(user_sid_sha256_prefix);
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&name)
        .is_ok()
}

pub fn live_roundtrip(user_sid_sha256_prefix: &str, payload: &str) -> Result<String, String> {
    use std::io::{BufRead, BufReader, Write};

    let name = pipe_name(user_sid_sha256_prefix);
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&name)
        .map_err(|err| err.to_string())?;
    pipe.write_all(encode_frame(payload).as_bytes())
        .map_err(|err| err.to_string())?;
    pipe.flush().map_err(|err| err.to_string())?;
    let mut reader = BufReader::new(pipe);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|err| err.to_string())?;
    let trimmed = line.trim();
    if trimmed.is_empty() {
        Err("The named pipe returned an empty frame.".to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_stubs_use_the_desktop_key() {
        assert_eq!(
            pipe_name("abcdef1234567890"),
            r"\\.\pipe\mutescroll-desktop-abcdef123456"
        );
        assert!(!host_ready(HostState::Idle));
        assert!(host_ready(HostState::Listening));
        assert!(accept_preamble(&preamble_line()));
        assert_eq!(SERVER_KEY, "mutescroll-library");
    }

    #[test]
    fn frames_one_json_object_per_line() {
        let framed = encode_frame(r#"{"jsonrpc":"2.0","id":1}"#);
        assert!(framed.ends_with('\n'));
        let (line, rest) = decode_frame(&format!("{framed}leftover")).unwrap();
        assert_eq!(line, r#"{"jsonrpc":"2.0","id":1}"#);
        assert_eq!(rest, "leftover");
        assert!(frame_ready(&framed));
        assert!(!frame_ready("partial"));
    }

    #[test]
    fn frames_split_across_reads() {
        let mut buffer = FrameBuffer::new();
        let first = buffer.push(br#"{"jsonrpc":"2.0""#).unwrap();
        assert!(first.is_empty());
        assert!(buffer.pending_len() > 0);
        let second = buffer
            .push(b",\"id\":1}\n{\"jsonrpc\":\"2.0\",\"id\":2}\n")
            .unwrap();
        assert_eq!(
            second,
            vec![
                r#"{"jsonrpc":"2.0","id":1}"#.to_string(),
                r#"{"jsonrpc":"2.0","id":2}"#.to_string()
            ]
        );
        assert_eq!(buffer.pending_len(), 0);
    }

    #[test]
    fn rejects_oversize_frames() {
        let mut buffer = FrameBuffer::new();
        let huge = vec![b'a'; MAX_FRAME_BYTES + 1];
        assert!(buffer.push(&huge).is_err());
    }

    #[test]
    #[ignore = "needs a live MuteScroll Desktop named pipe"]
    fn live_named_pipe_framing() {
        let prefix = std::env::var("MSD_PIPE_PREFIX").unwrap_or_else(|_| "abcdef123456".into());
        assert!(
            live_pipe_available(&prefix),
            "start MuteScroll Desktop, then rerun with --ignored"
        );
        let reply = live_roundtrip(&prefix, r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).unwrap();
        assert!(reply.contains("jsonrpc"));
    }
}
