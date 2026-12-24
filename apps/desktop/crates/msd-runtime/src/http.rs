//! Minimal HTTP/1.1 client for the loopback llama-server (no async runtime, so it is safe to call
//! from Tauri commands, the MCP host's tokio tasks and plain threads alike).
//!
//! One request per connection (`Connection: close`). Bodies with `Content-Length`, chunked
//! transfer encoding, or read-until-close are decoded. Dropping a streaming response closes the
//! socket, which is how a generation is cancelled (llama-server stops on disconnect).
//!
//! [`send_until`] and [`Response::wait_readable`] wait for the server with a cancel check every
//! [`CANCEL_POLL`], so Stop works while llama-server still reads the prompt (recent builds send
//! the response head only with the first token).

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// How often a cancellable wait checks its cancel flag (well under the 250 ms the contract asks).
pub const CANCEL_POLL: Duration = Duration::from_millis(25);

/// How a cancellable wait for the server ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// Bytes (or the end of the stream) are there: the next read does not block.
    Ready,
    /// `cancelled()` returned true first.
    Cancelled,
    /// The deadline passed first.
    TimedOut,
}

/// Wait until `stream` has bytes to read, `cancelled()` is true or `deadline` passes.
///
/// The socket is switched to non-blocking for a `peek` every [`CANCEL_POLL`] instead of using
/// short read timeouts: Winsock documents a timed-out blocking receive as leaving the
/// connection in an indeterminate state, and a peek never consumes data.
pub fn wait_socket(
    stream: &TcpStream,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<Wait> {
    stream.set_nonblocking(true)?;
    let mut probe = [0u8; 1];
    let result = loop {
        match stream.peek(&mut probe) {
            // Data, or 0 for a closed connection: either way a read returns at once.
            Ok(_) => break Ok(Wait::Ready),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            // Reset and similar errors: let the next read report them.
            Err(_) => break Ok(Wait::Ready),
        }
        if cancelled() {
            break Ok(Wait::Cancelled);
        }
        let now = Instant::now();
        if now >= deadline {
            break Ok(Wait::TimedOut);
        }
        std::thread::sleep(CANCEL_POLL.min(deadline - now));
    };
    stream.set_nonblocking(false)?;
    result
}

pub struct Response {
    pub status: u16,
    headers: Vec<(String, String)>,
    body: BufReader<Body>,
    stream: TcpStream,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn read_body(&mut self, limit: usize) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        (&mut self.body)
            .take(limit as u64 + 1)
            .read_to_end(&mut out)?;
        if out.len() > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "response too large",
            ));
        }
        Ok(out)
    }

    pub fn json(&mut self, limit: usize) -> io::Result<serde_json::Value> {
        let bytes = self.read_body(limit)?;
        serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// Next line of the decoded body without the line ending; `None` at the end.
    pub fn next_line(&mut self) -> io::Result<Option<String>> {
        let mut line = String::new();
        if self.body.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        while line.ends_with('\n') || line.ends_with('\r') {
            line.pop();
        }
        Ok(Some(line))
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) {
        let _ = self.stream.set_read_timeout(timeout);
    }

    /// Close the connection now (cancel a stream).
    pub fn abort(&self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    /// Wait until the next [`Response::next_line`] can make progress without blocking (bytes
    /// already buffered or on the socket), `cancelled()` is true, or `deadline` passes.
    pub fn wait_readable(
        &self,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<Wait> {
        if !self.body.buffer().is_empty() || self.body.get_ref().has_buffered() {
            return Ok(Wait::Ready);
        }
        wait_socket(&self.stream, deadline, cancelled)
    }
}

impl Drop for Response {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

enum Body {
    Fixed {
        r: BufReader<TcpStream>,
        left: u64,
    },
    Chunked {
        r: BufReader<TcpStream>,
        left: u64,
        done: bool,
    },
    UntilClose(BufReader<TcpStream>),
}

impl Body {
    /// True when a read can return without touching the socket.
    fn has_buffered(&self) -> bool {
        match self {
            Body::Fixed { r, left } => *left == 0 || !r.buffer().is_empty(),
            Body::Chunked { r, done, .. } => *done || !r.buffer().is_empty(),
            Body::UntilClose(r) => !r.buffer().is_empty(),
        }
    }
}

impl Read for Body {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Body::Fixed { r, left } => {
                if *left == 0 {
                    return Ok(0);
                }
                let max = buf.len().min(*left as usize);
                let n = r.read(&mut buf[..max])?;
                if n == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "body ended early",
                    ));
                }
                *left -= n as u64;
                Ok(n)
            }
            Body::Chunked { r, left, done } => {
                if *done {
                    return Ok(0);
                }
                if *left == 0 {
                    let mut size_line = String::new();
                    if r.read_line(&mut size_line)? == 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "chunk header missing",
                        ));
                    }
                    let hex = size_line.trim().split(';').next().unwrap_or("").trim();
                    let size = u64::from_str_radix(hex, 16).map_err(|_| {
                        io::Error::new(io::ErrorKind::InvalidData, "bad chunk size")
                    })?;
                    if size == 0 {
                        // Trailers until the blank line.
                        loop {
                            let mut t = String::new();
                            if r.read_line(&mut t)? == 0 || t == "\r\n" || t == "\n" {
                                break;
                            }
                        }
                        *done = true;
                        return Ok(0);
                    }
                    *left = size;
                }
                let max = buf.len().min(*left as usize);
                let n = r.read(&mut buf[..max])?;
                if n == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "chunk ended early",
                    ));
                }
                *left -= n as u64;
                if *left == 0 {
                    let mut crlf = [0u8; 2];
                    r.read_exact(&mut crlf)?;
                }
                Ok(n)
            }
            Body::UntilClose(r) => r.read(buf),
        }
    }
}

pub struct Request<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub api_key: Option<&'a str>,
    pub json: Option<&'a serde_json::Value>,
    /// Ask for server-sent events.
    pub sse: bool,
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
}

impl<'a> Request<'a> {
    pub fn get(path: &'a str) -> Self {
        Self {
            method: "GET",
            path,
            api_key: None,
            json: None,
            sse: false,
            connect_timeout: Duration::from_secs(2),
            read_timeout: Duration::from_secs(30),
        }
    }

    pub fn post(path: &'a str, json: &'a serde_json::Value) -> Self {
        Self {
            method: "POST",
            json: Some(json),
            ..Self::get(path)
        }
    }

    pub fn key(mut self, key: &'a str) -> Self {
        self.api_key = Some(key);
        self
    }

    pub fn timeout(mut self, read: Duration) -> Self {
        self.read_timeout = read;
        self
    }

    pub fn sse(mut self) -> Self {
        self.sse = true;
        self
    }
}

/// Send `req` to `127.0.0.1:port`.
pub fn send(port: u16, req: &Request<'_>) -> io::Result<Response> {
    let stream = write_request(port, req)?;
    read_response(stream, req)
}

/// [`send`] that can be cancelled while it waits for the response head: `cancelled` is checked
/// every [`CANCEL_POLL`] until the first byte arrives or `req.read_timeout` passes. `Ok(None)`
/// means it was cancelled; the connection is closed then, which tells llama-server to drop the
/// request. A timeout is an [`io::ErrorKind::TimedOut`] error.
pub fn send_until(
    port: u16,
    req: &Request<'_>,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<Option<Response>> {
    let deadline = Instant::now() + req.read_timeout;
    let stream = write_request(port, req)?;
    match wait_socket(&stream, deadline, cancelled)? {
        Wait::Ready => read_response(stream, req).map(Some),
        Wait::Cancelled => {
            let _ = stream.shutdown(Shutdown::Both);
            Ok(None)
        }
        Wait::TimedOut => {
            let _ = stream.shutdown(Shutdown::Both);
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "no response in time",
            ))
        }
    }
}

fn write_request(port: u16, req: &Request<'_>) -> io::Result<TcpStream> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let stream = TcpStream::connect_timeout(&addr, req.connect_timeout)?;
    stream.set_nodelay(true).ok();
    stream.set_read_timeout(Some(req.read_timeout))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let body = match req.json {
        Some(v) => serde_json::to_vec(v).map_err(io::Error::other)?,
        None => Vec::new(),
    };
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nUser-Agent: MuteScrollDesktop\r\n",
        req.method, req.path
    );
    if let Some(key) = req.api_key {
        head.push_str(&format!("Authorization: Bearer {key}\r\n"));
    }
    if req.json.is_some() {
        head.push_str("Content-Type: application/json\r\n");
    }
    if req.method != "GET" || !body.is_empty() {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str(if req.sse {
        "Accept: text/event-stream\r\n\r\n"
    } else {
        "Accept: application/json\r\n\r\n"
    });
    let mut writer = stream.try_clone()?;
    writer.write_all(head.as_bytes())?;
    writer.write_all(&body)?;
    writer.flush()?;
    Ok(stream)
}

fn read_response(stream: TcpStream, req: &Request<'_>) -> io::Result<Response> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut status_line = String::new();
    if reader.read_line(&mut status_line)? == 0 {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "no response"));
    }
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad status line"))?;
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let find = |name: &str| {
        headers
            .iter()
            .find(|(k, _): &&(String, String)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };
    let body =
        if find("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
            Body::Chunked {
                r: reader,
                left: 0,
                done: false,
            }
        } else if let Some(len) = find("content-length").and_then(|v| v.parse::<u64>().ok()) {
            Body::Fixed {
                r: reader,
                left: len,
            }
        } else if req.method == "HEAD" || status == 204 || status == 304 {
            Body::Fixed { r: reader, left: 0 }
        } else {
            Body::UntilClose(reader)
        };
    Ok(Response {
        status,
        headers,
        body: BufReader::new(body),
        stream,
    })
}

/// POST JSON and parse a JSON reply (non-streaming). Non-2xx replies become errors with the
/// server's message.
pub fn post_json(
    port: u16,
    key: &str,
    path: &str,
    body: &serde_json::Value,
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let req = Request::post(path, body).key(key).timeout(timeout);
    let mut resp = send(port, &req).map_err(|e| format!("runtime request failed: {e}"))?;
    let value = resp
        .json(64 * 1024 * 1024)
        .map_err(|e| format!("runtime reply unreadable: {e}"))?;
    if !(200..300).contains(&resp.status) {
        return Err(format!(
            "runtime HTTP {}: {}",
            resp.status,
            error_message(&value)
        ));
    }
    Ok(value)
}

pub fn error_message(value: &serde_json::Value) -> String {
    value
        .pointer("/error/message")
        .or_else(|| value.get("error"))
        .and_then(|v| v.as_str())
        .unwrap_or("unknown error")
        .chars()
        .take(300)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn serve_once(response: &'static [u8]) -> (u16, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(s.try_clone().unwrap());
            let mut head = String::new();
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                head.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body).unwrap();
            head.push_str(&String::from_utf8_lossy(&body));
            s.write_all(response).unwrap();
            head
        });
        (port, handle)
    }

    #[test]
    fn fixed_length_json_with_bearer_key() {
        let (port, h) = serve_once(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}");
        let body = serde_json::json!({"a": 1});
        let v = post_json(port, "k123", "/x", &body, Duration::from_secs(5)).unwrap();
        assert_eq!(v["ok"], true);
        let seen = h.join().unwrap();
        assert!(seen.starts_with("POST /x HTTP/1.1\r\n"));
        assert!(seen.contains("Authorization: Bearer k123\r\n"));
        assert!(seen.ends_with("{\"a\":1}"));
    }

    #[test]
    fn chunked_sse_lines() {
        let (port, _h) = serve_once(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/event-stream\r\n\r\n\
              e\r\ndata: {\"a\":1}\n\r\n\
              7\r\n\ndata: \r\n\
              8\r\n[DONE]\n\n\r\n\
              0\r\n\r\n",
        );
        let body = serde_json::json!({});
        let mut resp = send(port, &Request::post("/s", &body).sse()).unwrap();
        assert_eq!(resp.status, 200);
        let mut lines = Vec::new();
        while let Some(line) = resp.next_line().unwrap() {
            lines.push(line);
        }
        assert_eq!(lines, vec!["data: {\"a\":1}", "", "data: [DONE]", ""]);
    }

    /// Accepts one request, then waits `delay` before `response`; reports how long the client
    /// stayed connected (it returns as soon as the client closes).
    fn hold_then_reply(
        delay: Duration,
        response: &'static [u8],
    ) -> (u16, thread::JoinHandle<Option<Duration>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let started = std::time::Instant::now();
            let mut reader = BufReader::new(s.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            // Read the body too, so a peek below sees only the client's close.
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body).unwrap();
            s.set_nonblocking(true).unwrap();
            let mut probe = [0u8; 1];
            while started.elapsed() < delay {
                match s.peek(&mut probe) {
                    Ok(0) => return Some(started.elapsed()),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(_) => return Some(started.elapsed()),
                    Ok(_) => {}
                }
                thread::sleep(Duration::from_millis(10));
            }
            s.set_nonblocking(false).unwrap();
            let _ = s.write_all(response);
            None
        });
        (port, handle)
    }

    #[test]
    fn send_until_stops_waiting_for_the_head_and_closes_the_connection() {
        let (port, server) = hold_then_reply(
            Duration::from_secs(10),
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}",
        );
        let stop_at = std::time::Instant::now() + Duration::from_millis(300);
        let body = serde_json::json!({});
        let req = Request::post("/v1/chat/completions", &body)
            .sse()
            .timeout(Duration::from_secs(30));
        let started = std::time::Instant::now();
        let resp = send_until(port, &req, &|| std::time::Instant::now() >= stop_at).unwrap();
        let took = started.elapsed();
        assert!(resp.is_none(), "cancelled");
        assert!(
            took < Duration::from_millis(600),
            "cancel seen within one poll: {took:?}"
        );
        let held = server
            .join()
            .unwrap()
            .expect("the server saw the disconnect");
        assert!(held < Duration::from_secs(2), "{held:?}");
    }

    #[test]
    fn send_until_times_out_and_passes_quick_replies_through() {
        let (port, _server) = hold_then_reply(
            Duration::from_secs(5),
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}",
        );
        let body = serde_json::json!({});
        let req = Request::post("/x", &body).timeout(Duration::from_millis(400));
        let started = std::time::Instant::now();
        let err = send_until(port, &req, &|| false).err().expect("timed out");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(2));

        let (port, _h) = serve_once(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"ok\":true}");
        let req = Request::post("/x", &body).timeout(Duration::from_secs(5));
        let mut resp = send_until(port, &req, &|| false).unwrap().unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.json(1024).unwrap()["ok"], true);
    }

    #[test]
    fn wait_readable_sees_buffered_lines_then_waits_for_the_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(s.try_clone().unwrap());
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            // Head and two lines at once, then a pause before the third.
            s.write_all(b"HTTP/1.1 200 OK\r\n\r\none\ntwo\n").unwrap();
            s.flush().unwrap();
            thread::sleep(Duration::from_millis(700));
            let _ = s.write_all(b"three\n");
        });
        let mut resp = send(port, &Request::get("/s")).unwrap();
        let far = std::time::Instant::now() + Duration::from_secs(5);
        assert_eq!(resp.wait_readable(far, &|| false).unwrap(), Wait::Ready);
        assert_eq!(resp.next_line().unwrap().as_deref(), Some("one"));
        // "two" is already in the buffer.
        assert_eq!(resp.wait_readable(far, &|| true).unwrap(), Wait::Ready);
        assert_eq!(resp.next_line().unwrap().as_deref(), Some("two"));
        let soon = std::time::Instant::now() + Duration::from_millis(150);
        assert_eq!(resp.wait_readable(soon, &|| false).unwrap(), Wait::TimedOut);
        let started = std::time::Instant::now();
        assert_eq!(resp.wait_readable(far, &|| false).unwrap(), Wait::Ready);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(resp.next_line().unwrap().as_deref(), Some("three"));
        server.join().unwrap();
    }

    #[test]
    fn error_replies_carry_the_message() {
        let (port, _h) = serve_once(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 40\r\n\r\n{\"error\":{\"message\":\"Invalid API Key\"}}\n");
        let err = post_json(
            port,
            "bad",
            "/v1/embeddings",
            &serde_json::json!({}),
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(
            err.contains("401") && err.contains("Invalid API Key"),
            "{err}"
        );
    }
}
