//! Minimal HTTP/1.1 client for the loopback llama-server (no async runtime, so it is safe to call
//! from Tauri commands, the MCP host's tokio tasks and plain threads alike).
//!
//! One request per connection (`Connection: close`). Bodies with `Content-Length`, chunked
//! transfer encoding, or read-until-close are decoded. Dropping a streaming response closes the
//! socket, which is how a generation is cancelled (llama-server stops on disconnect).

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::time::Duration;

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
