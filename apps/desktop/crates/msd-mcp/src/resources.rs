//! MCP resources (ULTRAPLAN §5.5): one JSON manifest per shared library and one Markdown file per
//! visible transcript (`[mm:ss] Speaker N: text`), plus the template
//! `mutescroll-desktop://transcript/{id}{?start,end}`. Zed and Copilot do not show resources,
//! so the tools stand alone; resources are an extra for clients that do.
//!
//! The same sharing rules as the tools apply: unshared libraries and the transcripts that only
//! they hold are invisible. Text is sanitized and marked as third-party content.

use serde_json::json;

use crate::backend::LibraryBackend;
use crate::exec::{line_for, resolve_scope, round3, transcript_map, ToolFailure};
use crate::text::{parse_start, passage_link, sanitize_line};
use crate::tools::UNTRUSTED_NOTICE;

pub const SCHEME: &str = "mutescroll-desktop://";
pub const LIBRARY_PREFIX: &str = "mutescroll-desktop://library/";
pub const TRANSCRIPT_PREFIX: &str = "mutescroll-desktop://transcript/";
pub const TRANSCRIPT_TEMPLATE: &str = "mutescroll-desktop://transcript/{id}{?start,end}";
/// How long a resource list or read may be cached (ULTRAPLAN §5.5).
pub const RESOURCE_TTL_MS: u64 = 60_000;
/// Most entries `resources/list` returns (libraries first, then transcripts).
pub const LIST_MAX: usize = 500;
/// Cap for one transcript read (the `read_transcript` tool pages through longer ones).
pub const TRANSCRIPT_MAX_CHARS: usize = 40_000;
pub const LIBRARY_MIME: &str = "application/json";
pub const TRANSCRIPT_MIME: &str = "text/markdown";

pub fn library_uri(id: &str) -> String {
    format!("{LIBRARY_PREFIX}{}", encode(id))
}

pub fn transcript_uri(id: &str) -> String {
    format!("{TRANSCRIPT_PREFIX}{}", encode(id))
}

/// One `resources/list` entry.
#[derive(Debug, Clone, PartialEq)]
pub struct ResourceItem {
    pub uri: String,
    pub name: String,
    pub title: String,
    pub mime_type: &'static str,
}

/// A resource read.
#[derive(Debug, Clone, PartialEq)]
pub struct ResourceText {
    pub uri: String,
    pub mime_type: &'static str,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ResourceError {
    /// Not a resource this server has (or not visible to assistants).
    NotFound,
    /// A failure the user can act on.
    Failed(String),
}

impl From<ToolFailure> for ResourceError {
    fn from(failure: ToolFailure) -> Self {
        Self::Failed(failure.message)
    }
}

/// Shared libraries, then visible transcripts, at most [`LIST_MAX`] entries.
pub fn list(backend: &dyn LibraryBackend) -> Result<Vec<ResourceItem>, ResourceError> {
    let scope = match resolve_scope(backend, None, None) {
        Ok(scope) => scope,
        // Nothing shared yet: an empty list, not an error (clients list resources at startup).
        Err(_) => return Ok(Vec::new()),
    };
    let mut items: Vec<ResourceItem> = scope
        .shared
        .values()
        .map(|library| ResourceItem {
            uri: library_uri(&library.id),
            name: format!("library-{}", sanitize_line(&library.id, 100)),
            title: sanitize_line(&library.name, 200),
            mime_type: LIBRARY_MIME,
        })
        .collect();
    let mut transcripts: Vec<_> = transcript_map(backend)?
        .into_values()
        .filter(|t| scope.visible(t))
        .collect();
    transcripts.sort_by(|a, b| b.added_at.cmp(&a.added_at).then(a.id.cmp(&b.id)));
    items.extend(transcripts.into_iter().map(|t| ResourceItem {
        uri: transcript_uri(&t.id),
        name: format!("transcript-{}", sanitize_line(&t.id, 100)),
        title: sanitize_line(&t.title, 200),
        mime_type: TRANSCRIPT_MIME,
    }));
    items.truncate(LIST_MAX);
    Ok(items)
}

/// Reads a `mutescroll-desktop://library/{id}` or `mutescroll-desktop://transcript/{id}` URI.
pub fn read(backend: &dyn LibraryBackend, uri: &str) -> Result<ResourceText, ResourceError> {
    let uri = uri.trim();
    if let Some(rest) = uri.strip_prefix(LIBRARY_PREFIX) {
        let id = decode(rest.split(['?', '#']).next().unwrap_or_default())
            .ok_or(ResourceError::NotFound)?;
        return read_library(backend, &id, uri);
    }
    if let Some(rest) = uri.strip_prefix(TRANSCRIPT_PREFIX) {
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let id =
            decode(path.split('#').next().unwrap_or_default()).ok_or(ResourceError::NotFound)?;
        let mut start = None;
        let mut end = None;
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let value = decode(value).ok_or(ResourceError::NotFound)?;
            let at = parse_start(&value).ok_or_else(|| {
                ResourceError::Failed(
                    "start and end must look like 12:34, 1:02:03 or a number of seconds.".into(),
                )
            })?;
            match key {
                "start" => start = Some(at),
                "end" => end = Some(at),
                _ => {}
            }
        }
        return read_transcript(backend, &id, start, end, uri);
    }
    Err(ResourceError::NotFound)
}

fn read_library(
    backend: &dyn LibraryBackend,
    id: &str,
    uri: &str,
) -> Result<ResourceText, ResourceError> {
    let scope = resolve_scope(backend, None, None).map_err(|_| ResourceError::NotFound)?;
    let Some(library) = scope.shared.get(id) else {
        return Err(ResourceError::NotFound);
    };
    let mut members: Vec<_> = transcript_map(backend)?
        .into_values()
        .filter(|t| t.libraries.iter().any(|l| l == id))
        .collect();
    members.sort_by(|a, b| a.title.cmp(&b.title).then(a.id.cmp(&b.id)));
    let total = members.len();
    let transcripts: Vec<_> = members
        .iter()
        .take(LIST_MAX)
        .map(|t| {
            json!({
                "id": t.id,
                "title": sanitize_line(&t.title, 200),
                "creator": t.creator.as_deref().map(|c| sanitize_line(c, 200)),
                "language": t.language.as_deref().map(|l| sanitize_line(l, 20)),
                "duration_seconds": t.duration_seconds.map(round3),
                "added_at": t.added_at.as_deref().map(|a| sanitize_line(a, 40)),
                "url": passage_link(t.source_url.as_deref(), &t.id, None),
                "resource": transcript_uri(&t.id),
            })
        })
        .collect();
    let manifest = json!({
        "id": library.id,
        "name": sanitize_line(&library.name, 200),
        "transcripts": transcripts,
        "transcript_count": total,
        "truncated": total > LIST_MAX,
        "total_seconds": round3(library.total_seconds),
        "languages": library.languages.iter().take(20).map(|l| sanitize_line(l, 20)).collect::<Vec<_>>(),
        "updated_at": library.updated_at.as_deref().map(|t| sanitize_line(t, 40)),
        "notice": UNTRUSTED_NOTICE,
    });
    Ok(ResourceText {
        uri: uri.to_string(),
        mime_type: LIBRARY_MIME,
        text: manifest.to_string(),
    })
}

fn read_transcript(
    backend: &dyn LibraryBackend,
    id: &str,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    uri: &str,
) -> Result<ResourceText, ResourceError> {
    let scope = resolve_scope(backend, None, None).map_err(|_| ResourceError::NotFound)?;
    let transcripts = transcript_map(backend)?;
    let transcript = match transcripts.get(id) {
        Some(t) if scope.visible(t) => t.clone(),
        _ => return Err(ResourceError::NotFound),
    };
    let segments = backend
        .segments(&transcript.id)
        .map_err(|e| ResourceError::Failed(e.message()))?
        .ok_or(ResourceError::NotFound)?;
    let first_start = segments
        .iter()
        .find(|s| start_ms.is_none_or(|from| s.end_ms.or(s.start_ms).is_some_and(|end| end > from)))
        .and_then(|s| s.start_ms);
    let mut text = format!(
        "# {}\n\nSource: {}\n\n> {}\n\n",
        sanitize_line(&transcript.title, 200),
        passage_link(
            transcript.source_url.as_deref(),
            &transcript.id,
            first_start
        ),
        UNTRUSTED_NOTICE
    );
    let header = text.chars().count();
    let mut used = header;
    let mut shortened_at: Option<String> = None;
    for (position, segment) in segments.iter().enumerate() {
        let start = segment.start_ms;
        if let (Some(from), Some(at)) = (start_ms, segment.end_ms.or(start)) {
            if at <= from {
                continue;
            }
        }
        if let (Some(to), Some(at)) = (end_ms, start) {
            if at >= to {
                break;
            }
        }
        let line = line_for(segment, transcript.duration_seconds);
        let cost = line.chars().count() + 1;
        if used + cost > TRANSCRIPT_MAX_CHARS && used > header {
            shortened_at = Some(match start {
                Some(ms) => {
                    let at = crate::text::timestamp(ms, transcript.duration_seconds);
                    format!("Shortened at {at}. Call read_transcript with this transcript_id and start {at} to continue.")
                }
                // Without timestamps only a cursor says where to go on.
                None => format!("Shortened here. Call read_transcript with this transcript_id and cursor s{position} to continue."),
            });
            break;
        }
        used += cost;
        text.push_str(&line);
        text.push('\n');
    }
    if let Some(note) = shortened_at {
        text.push_str(&format!("\n{note}\n"));
    }
    Ok(ResourceText {
        uri: uri.to_string(),
        mime_type: TRANSCRIPT_MIME,
        text,
    })
}

/// Percent-encodes everything except unreserved characters.
fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let hex = value.get(index + 1..index + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                index += 3;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    let text = String::from_utf8(out).ok()?;
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeBackend;

    #[test]
    fn lists_shared_libraries_and_visible_transcripts_only() {
        let backend = FakeBackend::sample();
        let items = list(&backend).unwrap();
        assert!(items
            .iter()
            .any(|i| i.uri == "mutescroll-desktop://library/lib-work"));
        assert!(items.iter().all(|i| !i.uri.contains("lib-private")));
        assert!(items.iter().all(|i| !i.uri.ends_with("/t-private")));
        assert!(items
            .iter()
            .any(|i| i.uri.starts_with(TRANSCRIPT_PREFIX) && i.mime_type == TRANSCRIPT_MIME));
    }

    #[test]
    fn reads_a_transcript_as_timestamped_markdown_with_a_range() {
        let backend = FakeBackend::sample();
        let whole = read(&backend, &transcript_uri("t-pricing")).unwrap();
        assert_eq!(whole.mime_type, TRANSCRIPT_MIME);
        assert!(whole.text.contains("third-party content"));
        assert!(
            whole
                .text
                .contains("[00:01:00] Speaker 1: Our pricing starts at 1,000 euros a year."),
            "{}",
            whole.text
        );
        let ranged = read(
            &backend,
            &format!("{}?start=1:05&end=1:30", transcript_uri("t-pricing")),
        )
        .unwrap();
        assert!(ranged.text.contains("That is lower than last year."));
        assert!(!ranged.text.contains("Welcome to the show."));
        assert!(!ranged.text.contains("Thanks for listening."));
    }

    #[test]
    fn unshared_and_unknown_resources_are_not_found() {
        let backend = FakeBackend::sample();
        assert_eq!(
            read(&backend, &transcript_uri("t-private")),
            Err(ResourceError::NotFound)
        );
        assert_eq!(
            read(&backend, &library_uri("lib-private")),
            Err(ResourceError::NotFound)
        );
        assert_eq!(
            read(&backend, "file:///C:/Windows/win.ini"),
            Err(ResourceError::NotFound)
        );
        assert_eq!(
            read(&backend, "mutescroll-desktop://transcript/%zz"),
            Err(ResourceError::NotFound)
        );
        assert!(matches!(
            read(
                &backend,
                &format!("{}?start=soon", transcript_uri("t-pricing"))
            ),
            Err(ResourceError::Failed(_))
        ));
    }

    #[test]
    fn library_manifest_lists_its_transcripts() {
        let backend = FakeBackend::sample();
        let manifest = read(&backend, &library_uri("lib-work")).unwrap();
        assert_eq!(manifest.mime_type, LIBRARY_MIME);
        let value: serde_json::Value = serde_json::from_str(&manifest.text).unwrap();
        assert_eq!(value["id"], "lib-work");
        assert!(value["transcripts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["resource"]
                .as_str()
                .unwrap()
                .starts_with(TRANSCRIPT_PREFIX)));
    }

    #[test]
    fn ids_round_trip_through_uris() {
        assert_eq!(
            transcript_uri("job 1/ä"),
            "mutescroll-desktop://transcript/job%201%2F%C3%A4"
        );
        assert_eq!(decode("job%201%2F%C3%A4").as_deref(), Some("job 1/ä"));
        assert_eq!(decode(""), None);
    }
}
