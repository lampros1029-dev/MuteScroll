//! Transcript identity: job id, then canonical URL, then content hash.

use sha2::{Digest, Sha256};

pub fn identity_key(job_id: Option<&str>, source_url: Option<&str>, content_sha: &str) -> String {
    if let Some(job) = job_id.map(str::trim).filter(|item| !item.is_empty()) {
        return format!("job:{job}");
    }
    if let Some(url) = source_url.and_then(canonical_url) {
        return format!("url:{url}");
    }
    format!("hash:{content_sha}")
}

pub fn transcript_id(identity_key: &str) -> String {
    let digest = Sha256::digest(identity_key.as_bytes());
    format!("tr_{}", hex_prefix(&digest, 16))
}

/// Whether `text` is an id [`transcript_id`] makes (the name of a file in `sources\` may be any).
pub fn is_transcript_id(text: &str) -> bool {
    text.strip_prefix("tr_").is_some_and(|hex| {
        hex.len() == 16 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

pub fn content_sha(normalized_text: &str) -> String {
    let digest = Sha256::digest(normalized_text.as_bytes());
    hex_prefix(&digest, 64)
}

pub fn public_id(transcript_id: &str, ord: u32, text: &str) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(transcript_id.as_bytes());
    hasher.update(&ord.to_le_bytes());
    hasher.update(text.as_bytes());
    let hex = hasher.finalize().to_hex();
    format!("c_{}", &hex.as_str()[..12])
}

pub fn canonical_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_scheme = trimmed
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let (host_and_path, query) = without_scheme
        .split_once('?')
        .map(|(left, right)| (left, Some(right)))
        .unwrap_or((without_scheme, None));
    let host_and_path = host_and_path
        .split('#')
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    // Only the host is case-insensitive; paths and ids keep their case.
    let (host, path) = host_and_path
        .split_once('/')
        .map(|(host, path)| (host, Some(path)))
        .unwrap_or((host_and_path, None));
    let mut host = host.to_ascii_lowercase();
    if let Some(stripped) = host.strip_prefix("www.") {
        host = stripped.to_string();
    }
    if host.is_empty() {
        return None;
    }
    let base = match path {
        Some(path) if !path.is_empty() => format!("{host}/{path}"),
        _ => host,
    };
    let kept_query = query
        .map(|q| keep_identity_params(q.split('#').next().unwrap_or("")))
        .unwrap_or_default();
    if kept_query.is_empty() {
        Some(base)
    } else {
        Some(format!("{base}?{kept_query}"))
    }
}

fn keep_identity_params(query: &str) -> String {
    query
        .split('&')
        .filter(|pair| {
            let key = pair.split('=').next().unwrap_or("").to_ascii_lowercase();
            !(key.starts_with("utm_") || key == "si" || key == "feature")
        })
        .filter(|pair| !pair.is_empty())
        .collect::<Vec<_>>()
        .join("&")
}

fn hex_prefix(bytes: &[u8], chars: usize) -> String {
    let mut out = String::with_capacity(chars);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
        if out.len() >= chars {
            break;
        }
    }
    out.truncate(chars);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_id_wins() {
        assert_eq!(
            identity_key(Some("job_1"), Some("https://example.test"), "abc"),
            "job:job_1"
        );
    }

    #[test]
    fn strips_tracking_params() {
        assert_eq!(
            canonical_url("https://www.Example.test/watch?v=1&utm_source=x&si=abc").as_deref(),
            Some("example.test/watch?v=1")
        );
    }

    #[test]
    fn keeps_path_case_and_drops_fragments() {
        assert_eq!(
            canonical_url("https://WWW.Example.test/Watch/AbC#t=10").as_deref(),
            Some("example.test/Watch/AbC")
        );
        assert_eq!(
            identity_key(None, Some("https://example.test/v?id=Q1"), "sha"),
            "url:example.test/v?id=Q1"
        );
        assert_eq!(identity_key(None, Some("   "), "sha"), "hash:sha");
    }
}
