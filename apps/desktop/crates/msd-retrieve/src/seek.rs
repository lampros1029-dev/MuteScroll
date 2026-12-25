//! Seek links. `seek_url` is a Rust port of `apps/web/src/lib/seek-url.ts` with the same host
//! list (not widened). Anything else opens the in-app reader at that line ("Show line").

/// A link that opens the source at `seconds`, for hosts whose links take a start time.
/// Only http(s) links are returned.
pub fn seek_url(source: Option<&str>, seconds: f64) -> Option<String> {
    let source = source?.trim();
    if !seconds.is_finite() {
        return None;
    }
    let (scheme, rest) = source.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let at = seconds.max(0.0).floor() as u64;
    let (authority, path_and_more) = match rest.find(['/', '?', '#']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    if host.is_empty() {
        return None;
    }
    let (before_hash, _) = path_and_more.split_once('#').unwrap_or((path_and_more, ""));
    let (path, query) = before_hash.split_once('?').unwrap_or((before_hash, ""));
    let path = if path.is_empty() { "/" } else { path };

    if host == "youtu.be" {
        let id = path.trim_start_matches('/').split('/').next().unwrap_or("");
        return if id.is_empty() {
            None
        } else {
            Some(watch_url(id, at))
        };
    }
    if host == "youtube.com" || host == "m.youtube.com" || host == "music.youtube.com" {
        if path == "/watch" {
            let id = query_param(query, "v")?;
            return if id.is_empty() {
                None
            } else {
                Some(watch_url(&id, at))
            };
        }
        for prefix in ["/shorts/", "/live/", "/embed/"] {
            if let Some(rest) = path.strip_prefix(prefix) {
                let id = rest.split('/').next().unwrap_or("");
                return if id.is_empty() {
                    None
                } else {
                    Some(watch_url(id, at))
                };
            }
        }
        return None;
    }
    if host == "vimeo.com" || host == "player.vimeo.com" {
        let base = match source.split_once('#') {
            Some((head, _)) => head,
            None => source,
        };
        return Some(format!("{}#t={at}s", normalize_origin(base)));
    }
    None
}

/// `URL.toString()` lower-cases the scheme and host; keep the rest as written.
fn normalize_origin(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let split = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(split);
    let tail = if tail.is_empty() { "/" } else { tail };
    let tail = if tail.starts_with('?') {
        format!("/{tail}")
    } else {
        tail.to_string()
    };
    format!(
        "{}://{}{}",
        scheme.to_ascii_lowercase(),
        authority.to_ascii_lowercase(),
        tail
    )
}

fn watch_url(id: &str, at: u64) -> String {
    format!(
        "https://www.youtube.com/watch?v={}&t={at}s",
        encode_component(id)
    )
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == key {
            return Some(decode_component(v));
        }
    }
    None
}

fn decode_component(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `URLSearchParams` form encoding for the video id.
fn encode_component(raw: &str) -> String {
    let mut out = String::new();
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// In-app reader link. Incoming links are validated by the shell; they only navigate.
pub fn in_app_seek(transcript_id: &str, start_ms: Option<u64>) -> String {
    let seconds = start_ms.unwrap_or(0) / 1000;
    format!("mutescroll-desktop://open?transcript={transcript_id}&t={seconds}")
}

/// The link for a cited moment: the source at that second when possible, else the reader.
/// Returns `(link, kind)` with kind `source` or `reader`.
pub fn citation_link(
    source_url: Option<&str>,
    transcript_id: &str,
    start_ms: Option<u64>,
) -> (String, &'static str) {
    if let Some(ms) = start_ms {
        if let Some(url) = seek_url(source_url, ms as f64 / 1000.0) {
            return (url, "source");
        }
    }
    (in_app_seek(transcript_id, start_ms), "reader")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors_the_website_rules() {
        assert_eq!(
            seek_url(Some("https://www.youtube.com/watch?v=abc123&list=x"), 754.9).as_deref(),
            Some("https://www.youtube.com/watch?v=abc123&t=754s")
        );
        assert_eq!(
            seek_url(Some("https://youtu.be/abc123?si=zz"), 12.0).as_deref(),
            Some("https://www.youtube.com/watch?v=abc123&t=12s")
        );
        assert_eq!(
            seek_url(Some("https://m.youtube.com/shorts/xyz"), 3.0).as_deref(),
            Some("https://www.youtube.com/watch?v=xyz&t=3s")
        );
        assert_eq!(
            seek_url(Some("https://vimeo.com/12345#t=1s"), 61.0).as_deref(),
            Some("https://vimeo.com/12345#t=61s")
        );
        assert_eq!(seek_url(Some("https://youtube.com/channel/x"), 1.0), None);
        assert_eq!(seek_url(Some("https://example.test/video"), 1.0), None);
        assert_eq!(seek_url(Some("ftp://youtu.be/abc"), 1.0), None);
        assert_eq!(seek_url(Some("not a url"), 1.0), None);
        assert_eq!(seek_url(None, 1.0), None);
        assert_eq!(
            seek_url(Some("https://www.youtube.com/watch?v=a%20b"), -5.0).as_deref(),
            Some("https://www.youtube.com/watch?v=a+b&t=0s")
        );
    }

    #[test]
    fn falls_back_to_the_reader() {
        assert_eq!(
            citation_link(Some("https://example.test/v"), "tr_1", Some(75_500)),
            (
                "mutescroll-desktop://open?transcript=tr_1&t=75".to_string(),
                "reader"
            )
        );
        assert_eq!(
            citation_link(Some("https://youtu.be/q"), "tr_1", Some(75_500)).1,
            "source"
        );
        assert_eq!(
            citation_link(Some("https://youtu.be/q"), "tr_1", None).1,
            "reader"
        );
    }
}
