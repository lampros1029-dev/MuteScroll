//! Desktop MCP tools. Server key `mutescroll-library`. Hosted apps/api-mcp tools stay frozen.
//! Five read-only tools. Local ask stays in the app (D26).

use serde_json::{json, Value};

pub const SERVER_KEY: &str = "mutescroll-library";
pub const SERVER_TITLE: &str = "MuteScroll Desktop";

pub fn tools_list() -> Value {
    json!([
        search_tool(),
        fetch_tool(),
        read_transcript_tool(),
        list_libraries_tool(),
        list_transcripts_tool()
    ])
}

fn annotations() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false
    })
}

fn search_tool() -> Value {
    json!({
        "name": "search",
        "description": "Search the user's MuteScroll transcript libraries on this computer. Returns short timestamped excerpts with links. Call fetch or read_transcript for more context.",
        "annotations": annotations(),
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["query"],
            "properties": {
                "query": {"type": "string", "minLength": 1, "maxLength": 500},
                "library": {"type": "string", "description": "Library id or name"},
                "transcript_id": {"type": "string"},
                "creator": {"type": "string"},
                "language": {"type": "string", "pattern": "^[a-z]{2}$"},
                "top_k": {"type": "integer", "minimum": 1, "maximum": 20, "default": 8},
                "max_per_transcript": {"type": "integer", "minimum": 1, "maximum": 10, "default": 2},
                "chatbot": {"type": "string", "description": "Optional chatbot id"}
            }
        }
    })
}

fn fetch_tool() -> Value {
    json!({
        "name": "fetch",
        "description": "Get the passage for an id from search, with surrounding context and its timestamp link.",
        "annotations": annotations(),
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id"],
            "properties": {
                "id": {"type": "string"},
                "context_seconds": {"type": "integer", "minimum": 0, "maximum": 600, "default": 45},
                "chatbot": {"type": "string"}
            }
        }
    })
}

fn read_transcript_tool() -> Value {
    json!({
        "name": "read_transcript",
        "description": "Read a transcript in order from a start time, with timestamps. Use next_cursor to continue.",
        "annotations": annotations(),
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["transcript_id"],
            "properties": {
                "transcript_id": {"type": "string"},
                "start": {"type": "string"},
                "max_chars": {"type": "integer", "minimum": 500, "maximum": 20000, "default": 8000},
                "cursor": {"type": "string"}
            }
        }
    })
}

fn list_libraries_tool() -> Value {
    json!({
        "name": "list_libraries",
        "description": "List the transcript libraries the user shares with assistants, with transcript counts, total duration and languages.",
        "annotations": annotations(),
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {}
        }
    })
}

/// Assistants stay blocked until the user connects one in the app.
pub fn assistants_blocked_message() -> &'static str {
    "Open MuteScroll Desktop and connect this assistant first."
}

const SAMPLE_LINES: &[(&str, &str, &str)] = &[
    ("sample-en", "00:12", "We kept the words as they were said."),
    (
        "sample-en",
        "18:02",
        "Every answer shows where it was said.",
    ),
    ("sample-el", "00:05", "Η οικονομία της Ελλάδας."),
];

pub fn search_sample(query: &str) -> Vec<String> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    SAMPLE_LINES
        .iter()
        .filter(|(_, _, text)| {
            text.to_lowercase().contains(&needle)
                || needle
                    .split_whitespace()
                    .any(|part| text.to_lowercase().contains(part))
        })
        .map(|(id, stamp, text)| format!("[{stamp}] {text} ({id})"))
        .collect()
}

pub fn call_tool(name: &str, assistants_allowed: bool) -> Value {
    call_tool_query(name, assistants_allowed, "")
}

pub fn call_tool_query(name: &str, assistants_allowed: bool, query: &str) -> Value {
    if !assistants_allowed {
        return json!({
            "isError": true,
            "content": [{ "type": "text", "text": assistants_blocked_message() }]
        });
    }
    match name {
        "search" => {
            let hits = search_sample(if query.is_empty() { "said" } else { query });
            let text = if hits.is_empty() {
                "Your transcripts don't cover this.".to_string()
            } else {
                hits.join("\n")
            };
            json!({
                "isError": false,
                "content": [{ "type": "text", "text": text }]
            })
        }
        "fetch" => json!({
            "isError": false,
            "content": [{ "type": "text", "text": "Fetch returns the passage for a search id, with surrounding context." }]
        }),
        "read_transcript" => json!({
            "isError": false,
            "content": [{ "type": "text", "text": "Read a transcript in order from a start time, with timestamps." }]
        }),
        "list_libraries" => json!({
            "isError": false,
            "content": [{ "type": "text", "text": "List the transcript libraries shared with assistants on this PC." }]
        }),
        "list_transcripts" => json!({
            "isError": false,
            "content": [{ "type": "text", "text": "List transcripts in the shared libraries on this PC." }]
        }),
        _ => json!({
            "isError": true,
            "content": [{ "type": "text", "text": "Unknown tool." }]
        }),
    }
}

fn list_transcripts_tool() -> Value {
    json!({
        "name": "list_transcripts",
        "description": "List transcripts in the shared libraries. Filter by library, by title or creator text, or by language.",
        "annotations": annotations(),
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "library": {"type": "string"},
                "query": {"type": "string"},
                "language": {"type": "string"},
                "limit": {"type": "integer", "minimum": 1, "maximum": 100, "default": 25},
                "cursor": {"type": "string"},
                "chatbot": {"type": "string"}
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_read_only_tools_in_order() {
        let tools = tools_list();
        let names: Vec<_> = tools
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            [
                "search",
                "fetch",
                "read_transcript",
                "list_libraries",
                "list_transcripts"
            ]
        );
        assert_eq!(SERVER_KEY, "mutescroll-library");
    }

    #[test]
    fn tools_refuse_until_connect() {
        let blocked = call_tool("search", false);
        assert_eq!(blocked["isError"], true);
        let allowed = call_tool("search", true);
        assert_eq!(allowed["isError"], false);
        let hits = search_sample("kept the words");
        assert!(hits.iter().any(|line| line.contains("kept the words")));
        let cited = call_tool_query("search", true, "kept the words");
        assert_eq!(cited["isError"], false);
    }
}
