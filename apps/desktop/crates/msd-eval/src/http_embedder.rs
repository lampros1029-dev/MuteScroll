//! Eval-only embedder: POST `/v1/embeddings` to a llama-server on 127.0.0.1 (plain HTTP, no
//! TLS, no external hosts). Applies the EmbeddingGemma prompts from ULTRAPLAN 3.7
//! (`EMBED_PROMPT_V = 1`): documents `title: none | text: …`, queries `task: search result | query: …`.
//! The app itself gets its embedder from lane L2's runtime through `msd_types::models()`.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use msd_types::Embedder;
use serde_json::{json, Value};

pub struct HttpEmbedder {
    host_port: String,
    model_id: String,
    dim: usize,
}

impl HttpEmbedder {
    /// `url` is `http://127.0.0.1:<port>`. Probes the server once for the dimension.
    pub fn connect(url: &str, model_id: &str) -> Result<Self, String> {
        let host_port = url
            .trim_end_matches('/')
            .strip_prefix("http://")
            .ok_or_else(|| "Only http://127.0.0.1:<port> is supported.".to_string())?
            .to_string();
        if !(host_port.starts_with("127.0.0.1:") || host_port.starts_with("localhost:")) {
            return Err("The eval embedder only talks to a local server.".to_string());
        }
        let mut embedder = Self {
            host_port,
            model_id: model_id.to_string(),
            dim: 0,
        };
        embedder.dim = embedder.post(&["probe".to_string()])?[0].len();
        Ok(embedder)
    }

    fn post(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let body = json!({ "input": inputs, "model": self.model_id }).to_string();
        let mut stream = TcpStream::connect(&self.host_port).map_err(|e| e.to_string())?;
        stream
            .set_read_timeout(Some(Duration::from_secs(300)))
            .map_err(|e| e.to_string())?;
        let request = format!(
            "POST /v1/embeddings HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            self.host_port,
            body.len(),
            body
        );
        stream
            .write_all(request.as_bytes())
            .map_err(|e| e.to_string())?;
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).map_err(|e| e.to_string())?;
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| "Bad HTTP response.".to_string())?;
        let head = String::from_utf8_lossy(&raw[..split]).to_string();
        let mut body = raw[split + 4..].to_vec();
        if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
            return Err(format!(
                "Embedding server answered {}",
                head.lines().next().unwrap_or("")
            ));
        }
        if head
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked")
        {
            body = dechunk(&body)?;
        }
        let value: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
        let mut rows: Vec<(usize, Vec<f32>)> = value
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| "No data in the embedding response.".to_string())?
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let index = item
                    .get("index")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize)
                    .unwrap_or(i);
                let vector = item
                    .get("embedding")
                    .and_then(Value::as_array)
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(Value::as_f64)
                            .map(|v| v as f32)
                            .collect()
                    })
                    .unwrap_or_default();
                (index, vector)
            })
            .collect();
        rows.sort_by_key(|(i, _)| *i);
        Ok(rows.into_iter().map(|(_, v)| v).collect())
    }
}

fn dechunk(body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let line_end = rest
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| "Bad chunked body.".to_string())?;
        let size_text = String::from_utf8_lossy(&rest[..line_end]).to_string();
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("0").trim(), 16)
            .map_err(|e| e.to_string())?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            break;
        }
        out.extend_from_slice(&rest[..size.min(rest.len())]);
        rest = &rest[(size + 2).min(rest.len())..];
    }
    Ok(out)
}

impl Embedder for HttpEmbedder {
    fn model_id(&self) -> String {
        self.model_id.clone()
    }
    fn dim(&self) -> usize {
        self.dim
    }
    fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let prompts: Vec<String> = texts
            .iter()
            .map(|t| format!("title: none | text: {t}"))
            .collect();
        let mut out = Vec::with_capacity(prompts.len());
        for batch in prompts.chunks(8) {
            out.extend(self.post(batch)?);
        }
        Ok(out)
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        let mut rows = self.post(&[format!("task: search result | query: {text}")])?;
        rows.pop()
            .ok_or_else(|| "No embedding returned.".to_string())
    }
}

/// A llama-server child for the eval run (killed on drop). CPU only, embeddings mode.
pub struct LocalServer {
    child: Child,
    pub url: String,
}

impl LocalServer {
    pub fn start(server_exe: &str, model: &str, port: u16) -> Result<Self, String> {
        let child = Command::new(server_exe)
            .args([
                "-m",
                model,
                "--embeddings",
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "-c",
                "4096",
                "-b",
                "2048",
                "-ub",
                "2048",
                "-ngl",
                "0",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("could not start {server_exe}: {e}"))?;
        let url = format!("http://127.0.0.1:{port}");
        let server = Self { child, url };
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(300) {
            if health(port) {
                return Ok(server);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err("The embedding server did not become healthy in 300 s.".to_string())
    }
}

fn health(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let request =
        format!("GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 64];
    match stream.read(&mut buf) {
        Ok(n) => String::from_utf8_lossy(&buf[..n]).contains(" 200"),
        Err(_) => false,
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
