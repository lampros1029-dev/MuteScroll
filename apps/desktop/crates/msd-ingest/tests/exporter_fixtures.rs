//! Every MuteScroll export format, produced by the real hosted exporters
//! (`tests/fixtures/generate.mjs`), parses back to the same text, times, speakers and metadata.

use std::fs;
use std::path::PathBuf;

use msd_ingest::ingest_bytes;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct ExpectedSegment {
    start_ms: u64,
    text: String,
    speaker: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Expected {
    job_id: String,
    title: String,
    language: String,
    duration_s: f64,
    source_url: Option<String>,
    segments: Vec<ExpectedSegment>,
}

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/exports")
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn expected_all() -> Vec<Expected> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir()).unwrap() {
        let path = entry.unwrap().path();
        if path.to_string_lossy().ends_with(".expected.json") {
            out.push(serde_json::from_slice(&fs::read(&path).unwrap()).unwrap());
        }
    }
    assert_eq!(out.len(), 3, "run tests/fixtures/generate.mjs");
    out
}

/// (file name, format, start-time resolution in ms, carries the title, carries metadata)
fn files_for(job: &str) -> Vec<(String, &'static str, u64, bool, bool)> {
    vec![
        (format!("rest-{job}.json"), "rest_json", 1, true, true),
        (
            format!("transcript-{job}.json"),
            "export_json",
            1,
            true,
            true,
        ),
        (
            format!("transcript-{job}.md"),
            "api_markdown",
            1000,
            true,
            true,
        ),
        (format!("copy-{job}.md"), "copy_markdown", 1000, true, true),
        (format!("transcript-{job}.txt"), "txt", 1000, false, false),
        (format!("transcript-{job}.docx"), "docx", 1000, true, false),
        (format!("transcript-{job}.srt"), "srt", 1, false, false),
        (format!("transcript-{job}.vtt"), "vtt", 1, false, false),
    ]
}

#[test]
fn every_export_format_round_trips() {
    for expected in expected_all() {
        let joined_expected = collapse(
            &expected
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        );
        for (name, format, resolution, has_title, has_meta) in files_for(&expected.job_id) {
            let bytes = fs::read(dir().join(&name)).unwrap_or_else(|_| panic!("missing {name}"));
            let outcome = ingest_bytes(&name, &bytes).unwrap_or_else(|err| panic!("{name}: {err}"));
            let t = &outcome.transcript;
            assert_eq!(t.source_format, format, "{name}: format");
            assert_eq!(outcome.report.format, format, "{name}: report format");
            // Text is kept verbatim (only whitespace between segments may differ).
            assert_eq!(collapse(&t.joined_text()), joined_expected, "{name}: text");
            // Job id from the file name or the JSON.
            if !name.starts_with("copy-") {
                assert_eq!(
                    t.job_id.as_deref(),
                    Some(expected.job_id.as_str()),
                    "{name}: job id"
                );
            }
            // Language: from metadata, or detected from the text.
            assert_eq!(
                t.language.as_deref(),
                Some(expected.language.as_str()),
                "{name}: language"
            );
            if has_title {
                assert_eq!(t.title, expected.title, "{name}: title");
            } else {
                assert!(
                    t.title.starts_with("Transcript from "),
                    "{name}: title {}",
                    t.title
                );
            }
            if has_meta {
                // Markdown layouts print whole seconds.
                let want = if resolution == 1000 {
                    expected.duration_s.floor()
                } else {
                    expected.duration_s
                };
                assert_eq!(t.duration_s, Some(want), "{name}: duration");
            }
            if name.starts_with("rest-") || name.starts_with("copy-") {
                assert_eq!(t.source_url, expected.source_url, "{name}: source url");
            }
            // Every parsed segment starts where an exported segment started.
            let starts: Vec<u64> = expected
                .segments
                .iter()
                .map(|s| s.start_ms / resolution * resolution)
                .collect();
            for segment in &t.segments {
                let start = segment
                    .start_ms
                    .unwrap_or_else(|| panic!("{name}: missing start"));
                assert!(
                    starts.contains(&start),
                    "{name}: start {start} not in {starts:?}"
                );
                assert!(segment.end_ms.unwrap() >= start, "{name}: end before start");
            }
            assert_eq!(
                t.segments[0].start_ms,
                Some(starts[0]),
                "{name}: first start"
            );
            // Formats that keep segment boundaries keep every segment and speaker.
            if !matches!(format, "srt" | "vtt") {
                assert_eq!(
                    t.segments.len(),
                    expected.segments.len(),
                    "{name}: segment count"
                );
                for (got, want) in t.segments.iter().zip(&expected.segments) {
                    assert_eq!(got.speaker, want.speaker, "{name}: speaker");
                    assert_eq!(got.text, want.text, "{name}: segment text");
                }
            } else {
                let labelled: Vec<_> = t
                    .segments
                    .iter()
                    .filter_map(|s| s.speaker.clone())
                    .collect();
                let want: Vec<_> = expected
                    .segments
                    .iter()
                    .filter_map(|s| s.speaker.clone())
                    .collect();
                assert_eq!(labelled, want, "{name}: speakers");
            }
        }
    }
}

#[test]
fn uncertain_spans_attach_from_json() {
    let name = "transcript-job_0f1e2d3c-4b5a-4968-8776-655443322110.json";
    let outcome = ingest_bytes(name, &fs::read(dir().join(name)).unwrap()).unwrap();
    let flagged: Vec<_> = outcome
        .transcript
        .segments
        .iter()
        .filter(|s| !s.uncertain.is_empty())
        .collect();
    assert_eq!(flagged.len(), 1);
    assert!(flagged[0].text.contains("1,250"));
}

#[test]
fn long_transcripts_use_hour_stamps() {
    let name = "transcript-job_22222222-3333-4444-8555-666666666666.txt";
    let outcome = ingest_bytes(name, &fs::read(dir().join(name)).unwrap()).unwrap();
    assert_eq!(
        outcome.transcript.segments.last().unwrap().start_ms,
        Some(3_723_000)
    );
}

/// (settings of the export, has times, has the title and facts in every format, has speakers)
const OPTIONS: [(&str, bool, bool, bool); 7] = [
    ("no-times", false, false, true),
    ("no-times-details", false, true, true),
    ("no-times-bare", false, false, false),
    ("paragraphs", true, true, true),
    ("paragraphs-no-times", false, true, true),
    ("details", true, true, true),
    ("bare", true, false, false),
];

#[test]
fn every_export_setting_keeps_every_word_and_adds_none() {
    let options = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/options");
    let mut checked = 0;
    for expected in expected_all() {
        let want = collapse(
            &expected
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        );
        let speakers = expected.segments.iter().any(|s| s.speaker.is_some());
        for (setting, times, details, labels) in OPTIONS {
            for ext in ["txt", "md", "docx"] {
                let name = format!("{setting}-{}.{ext}", expected.job_id);
                let Ok(bytes) = fs::read(options.join(&name)) else {
                    continue;
                };
                checked += 1;
                let t = ingest_bytes(&name, &bytes)
                    .unwrap_or_else(|err| panic!("{name}: {err}"))
                    .transcript;
                assert_eq!(collapse(&t.joined_text()), want, "{name}: text");
                assert_eq!(
                    t.segments.iter().all(|s| s.start_ms.is_some()),
                    times,
                    "{name}: times"
                );
                assert_eq!(
                    t.segments.iter().any(|s| s.speaker.is_some()),
                    labels && speakers,
                    "{name}: speakers"
                );
                assert_eq!(t.language.as_deref(), Some(expected.language.as_str()));
                if details {
                    assert_eq!(t.title, expected.title, "{name}: title");
                    assert_eq!(t.duration_s, Some(expected.duration_s.floor()), "{name}");
                    assert!(t.method.is_some(), "{name}: method");
                }
                if times {
                    assert_eq!(
                        t.segments[0].start_ms,
                        Some(expected.segments[0].start_ms / 1000 * 1000)
                    );
                }
                if speakers && labels {
                    let got: Vec<_> = t.segments.iter().map(|s| s.speaker.clone()).collect();
                    let own: Vec<_> = expected
                        .segments
                        .iter()
                        .map(|s| s.speaker.clone())
                        .collect();
                    assert_eq!(got, own, "{name}: speaker order");
                }
            }
        }
    }
    assert_eq!(checked, 42, "run tests/fixtures/generate.mjs");
}
