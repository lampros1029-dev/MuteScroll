//! Tool behaviour against an in-memory backend: scopes, sharing, caps, sanitizing, errors.

use msd_mcp::exec::{run_tool, ToolFailure, ToolOutput, UNKNOWN_ID_MESSAGE};
use msd_mcp::testing::FakeBackend;
use msd_mcp::tools::{SEARCH_MAX_CHARS, UNTRUSTED_NOTICE};
use serde_json::{json, Map, Value};

fn args(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn ok(backend: &FakeBackend, tool: &str, value: Value) -> ToolOutput {
    run_tool(backend, tool, &args(value)).unwrap_or_else(|f| panic!("{tool}: {}", f.message))
}

fn err(backend: &FakeBackend, tool: &str, value: Value) -> ToolFailure {
    run_tool(backend, tool, &args(value)).expect_err("expected an error")
}

#[test]
fn search_returns_timestamped_excerpts_from_shared_libraries_only() {
    let backend = FakeBackend::sample();
    let out = ok(&backend, "search", json!({"query": "pricing"}));
    let results = out.structured["results"].as_array().unwrap();
    assert_eq!(out.result_count as usize, results.len());
    assert!(!results.is_empty());
    for hit in results {
        assert_ne!(hit["transcript_id"], "t-private", "unshared library leaked");
    }
    let first = &results[0];
    assert_eq!(first["id"], "c-pricing-1");
    assert_eq!(first["title"], "Pricing call");
    assert_eq!(first["timestamp"], "00:01:00");
    assert_eq!(first["start"], 60.0);
    assert_eq!(
        first["url"],
        "mutescroll-desktop://open?transcript=t-pricing&t=60"
    );
    assert_eq!(first["library"], "Work");
    assert_eq!(first["speaker"], "Speaker 1");
    assert_eq!(first["text"], "Our pricing starts at 1,000 euros a year.");
    assert_eq!(first["uncertain_words"], json!(["euros"]));
    assert_eq!(out.structured["confidence"], "high");
    assert_eq!(out.structured["search_mode"], "hybrid");
    assert_eq!(out.structured["truncated"], false);
    assert_eq!(out.structured["notice"], UNTRUSTED_NOTICE);
    assert_eq!(out.query_len, 7);
    let request = backend.last_search.lock().unwrap().clone().unwrap();
    assert_eq!(request.libraries, vec!["lib-work".to_string()]);
}

#[test]
fn search_caps_results_per_transcript_unless_one_is_named() {
    let backend = FakeBackend::sample();
    let out = ok(
        &backend,
        "search",
        json!({"query": "pricing welcome thanks", "max_per_transcript": 1}),
    );
    let per: Vec<&str> = out.structured["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| hit["transcript_id"].as_str().unwrap())
        .collect();
    assert_eq!(per, vec!["t-pricing"]);
    let named = ok(
        &backend,
        "search",
        json!({"query": "pricing welcome thanks", "transcript_id": "t-pricing", "max_per_transcript": 1}),
    );
    assert_eq!(named.result_count, 3);
}

#[test]
fn search_filters_language_creator_and_library() {
    let backend = FakeBackend::sample();
    let greek = ok(
        &backend,
        "search",
        json!({"query": "οικονομία pricing", "language": "el"}),
    );
    let ids: Vec<&str> = greek.structured["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| hit["transcript_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["t-greek"]);
    let creator = ok(
        &backend,
        "search",
        json!({"query": "pricing οικονομία", "creator": "studio b"}),
    );
    assert_eq!(creator.result_count, 1);
    let by_name = ok(
        &backend,
        "search",
        json!({"query": "pricing", "library": "work"}),
    );
    assert!(by_name.result_count > 0);
    let private = err(
        &backend,
        "search",
        json!({"query": "pricing", "library": "Private"}),
    );
    assert!(
        private.message.contains("No shared library"),
        "{}",
        private.message
    );
    let hidden = err(
        &backend,
        "search",
        json!({"query": "pricing", "transcript_id": "t-private"}),
    );
    assert!(hidden.message.contains("not in the shared libraries"));
}

#[test]
fn search_with_a_chatbot_uses_its_libraries() {
    let backend = FakeBackend::sample();
    let out = ok(
        &backend,
        "search",
        json!({"query": "pricing", "chatbot": "Sales coach"}),
    );
    assert!(out.result_count > 0);
    let missing = err(
        &backend,
        "search",
        json!({"query": "pricing", "chatbot": "nobody"}),
    );
    assert!(missing.message.contains("No chatbot named"));
    assert_eq!(missing.query_len, 7);
}

#[test]
fn search_reports_none_and_keyword_mode() {
    let mut backend = FakeBackend::sample();
    backend.search_mode = "keyword_only".into();
    let out = ok(&backend, "search", json!({"query": "zebra"}));
    assert_eq!(out.result_count, 0);
    assert_eq!(out.structured["confidence"], "none");
    assert_eq!(out.structured["search_mode"], "keyword_only");
    let note = out.structured["note"].as_str().unwrap();
    // Words alone cannot tell that something was never said.
    assert!(!note.contains("Your transcripts do not cover this"));
    assert!(note.contains("other words"));
    assert!(note.contains("Keyword search only"));
    backend.search_mode = "hybrid".into();
    let out = ok(&backend, "search", json!({"query": "zebra"}));
    let note = out.structured["note"].as_str().unwrap();
    assert_eq!(note, "Your transcripts do not cover this.");
}

#[test]
fn search_output_stays_under_the_cap() {
    let mut backend = FakeBackend::sample();
    let long = "pricing ".repeat(400);
    for passage in backend.passages.iter_mut() {
        passage.snippet = long.clone();
        passage.transcript_id = "t-pricing".into();
    }
    for index in 0..30 {
        let mut extra = backend.passages[1].clone();
        extra.id = format!("c-extra-{index}");
        backend.passages.push(extra);
    }
    let out = ok(
        &backend,
        "search",
        json!({"query": "pricing", "top_k": 20, "transcript_id": "t-pricing"}),
    );
    let text = out.structured.to_string();
    assert!(text.chars().count() <= SEARCH_MAX_CHARS, "{}", text.len());
    assert_eq!(out.structured["truncated"], true);
    assert!(out.structured["note"]
        .as_str()
        .unwrap()
        .contains("shortened"));
    for hit in out.structured["results"].as_array().unwrap() {
        assert!(hit["text"].as_str().unwrap().chars().count() <= 1_200);
    }
}

#[test]
fn search_validates_arguments() {
    let backend = FakeBackend::sample();
    assert!(err(&backend, "search", json!({}))
        .message
        .contains("\"query\" is required"));
    assert!(err(&backend, "search", json!({"query": "   "}))
        .message
        .contains("required"));
    assert!(err(&backend, "search", json!({"query": "x".repeat(501)}))
        .message
        .contains("longer"));
    assert!(err(&backend, "search", json!({"query": "x", "top_k": 0}))
        .message
        .contains("1 to 20"));
    assert!(
        err(&backend, "search", json!({"query": "x", "language": "eng"}))
            .message
            .contains("two-letter")
    );
    assert!(err(&backend, "search", json!({"query": "x", "bogus": 1}))
        .message
        .contains("Unknown argument"));
    // Lenient numbers: 5.0 and "5" both mean 5.
    assert!(run_tool(
        &backend,
        "search",
        &args(json!({"query": "pricing", "top_k": 5.0}))
    )
    .is_ok());
    assert!(run_tool(
        &backend,
        "search",
        &args(json!({"query": "pricing", "top_k": "5"}))
    )
    .is_ok());
}

#[test]
fn nothing_shared_is_an_actionable_error() {
    let mut backend = FakeBackend::sample();
    for library in backend.libraries.iter_mut() {
        library.shared = false;
    }
    let failure = err(&backend, "search", json!({"query": "pricing"}));
    assert!(failure.message.contains("turn on sharing"));
    let libraries = ok(&backend, "list_libraries", json!({}));
    assert_eq!(libraries.structured["libraries"], json!([]));
}

#[test]
fn fetch_returns_a_window_with_timestamps() {
    let backend = FakeBackend::sample();
    let out = ok(
        &backend,
        "fetch",
        json!({"id": "c-pricing-1", "context_seconds": 10}),
    );
    let text = out.structured["text"].as_str().unwrap();
    assert!(text.contains("[00:01:00] Speaker 1: Our pricing starts at 1,000 euros a year."));
    assert!(text.contains("[00:01:08] Speaker 2: That is lower than last year."));
    assert!(!text.contains("Thanks for listening"));
    assert_eq!(
        out.structured["url"],
        "mutescroll-desktop://open?transcript=t-pricing&t=60"
    );
    let meta = &out.structured["metadata"];
    assert_eq!(meta["transcript_id"], "t-pricing");
    assert_eq!(meta["library"], "Work");
    assert_eq!(meta["creator"], "Studio A");
    assert_eq!(meta["duration_seconds"], 3720.0);
    assert_eq!(meta["uncertain_words"], json!(["euros"]));
    let wide = ok(
        &backend,
        "fetch",
        json!({"id": "c-pricing-1", "context_seconds": 600}),
    );
    assert!(wide.structured["text"]
        .as_str()
        .unwrap()
        .contains("Welcome to the show."));
}

#[test]
fn fetch_refuses_stale_and_unshared_ids() {
    let backend = FakeBackend::sample();
    assert_eq!(
        err(&backend, "fetch", json!({"id": "gone"})).message,
        UNKNOWN_ID_MESSAGE
    );
    assert_eq!(
        err(&backend, "fetch", json!({"id": "c-private"})).message,
        UNKNOWN_ID_MESSAGE
    );
}

#[test]
fn read_transcript_pages_with_a_cursor() {
    let backend = FakeBackend::sample();
    let first = ok(
        &backend,
        "read_transcript",
        json!({"transcript_id": "t-pricing", "max_chars": 500}),
    );
    let segments = first.structured["segments"].as_array().unwrap();
    assert!(!segments.is_empty());
    assert_eq!(segments[0]["timestamp"], "00:00:00");
    assert_eq!(first.structured["title"], "Pricing call");
    let mut cursor = first.structured["next_cursor"].clone();
    let mut seen = segments.len();
    while let Some(next) = cursor.as_str() {
        let page = ok(
            &backend,
            "read_transcript",
            json!({"transcript_id": "t-pricing", "max_chars": 500, "cursor": next}),
        );
        seen += page.structured["segments"].as_array().unwrap().len();
        cursor = page.structured["next_cursor"].clone();
    }
    assert_eq!(seen, 4);
    let from = ok(
        &backend,
        "read_transcript",
        json!({"transcript_id": "t-pricing", "start": "1:01"}),
    );
    assert_eq!(from.structured["segments"][0]["timestamp"], "00:01:00");
    assert_eq!(
        from.structured["url"],
        "mutescroll-desktop://open?transcript=t-pricing&t=60"
    );
    let seconds = ok(
        &backend,
        "read_transcript",
        json!({"transcript_id": "t-pricing", "start": 3700}),
    );
    assert_eq!(
        seconds.structured["segments"][0]["text"],
        "Thanks for listening."
    );
    assert!(err(
        &backend,
        "read_transcript",
        json!({"transcript_id": "t-private"})
    )
    .message
    .contains("not in the shared libraries"));
    assert!(err(
        &backend,
        "read_transcript",
        json!({"transcript_id": "t-pricing", "cursor": "zz"})
    )
    .message
    .contains("cursor"));
    assert!(err(
        &backend,
        "read_transcript",
        json!({"transcript_id": "t-pricing", "start": "ab"})
    )
    .message
    .contains("start"));
}

#[test]
fn list_tools_show_shared_items_only() {
    let backend = FakeBackend::sample();
    let libraries = ok(&backend, "list_libraries", json!({}));
    assert_eq!(
        libraries.structured["libraries"].as_array().unwrap().len(),
        1
    );
    assert_eq!(libraries.structured["libraries"][0]["name"], "Work");
    let transcripts = ok(&backend, "list_transcripts", json!({}));
    let ids: Vec<&str> = transcripts.structured["transcripts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["t-pricing", "t-greek"]);
    let page = ok(&backend, "list_transcripts", json!({"limit": 1}));
    assert_eq!(page.structured["next_cursor"], "o1");
    let next = ok(
        &backend,
        "list_transcripts",
        json!({"limit": 1, "cursor": "o1"}),
    );
    assert_eq!(next.structured["transcripts"][0]["id"], "t-greek");
    assert_eq!(next.structured["next_cursor"], Value::Null);
    let filtered = ok(&backend, "list_transcripts", json!({"query": "studio b"}));
    assert_eq!(filtered.result_count, 1);
    let greek = ok(&backend, "list_transcripts", json!({"language": "el"}));
    assert_eq!(
        greek.structured["transcripts"][0]["url"],
        "mutescroll-desktop://open?transcript=t-greek&t=0"
    );
}

#[test]
fn ask_cites_shared_passages_and_labels_the_model() {
    let backend = FakeBackend::sample();
    let out = ok(
        &backend,
        "ask",
        json!({"question": "What is the price?", "chatbot": "coach"}),
    );
    assert_eq!(
        out.structured["answer"],
        "Pricing starts at 1,000 euros a year [1]."
    );
    let citations = out.structured["citations"].as_array().unwrap();
    assert_eq!(citations.len(), 1, "private citation must be dropped");
    assert_eq!(citations[0]["n"], 1);
    assert_eq!(citations[0]["timestamp"], "00:01:00");
    assert_eq!(out.structured["model"], "fake-model (1 libraries)");
    assert_eq!(
        out.structured["label"],
        "AI answer from fake-model (1 libraries) on this PC"
    );
    assert_eq!(out.query_len, 18);
}

#[test]
fn ask_explains_when_the_model_is_not_ready() {
    let mut backend = FakeBackend::sample();
    backend.answer = None;
    let failure = err(&backend, "ask", json!({"question": "What is the price?"}));
    assert!(failure.message.contains("not ready"), "{}", failure.message);
}
