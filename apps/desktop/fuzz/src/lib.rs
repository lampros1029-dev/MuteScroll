//! Fuzz harnesses for the transcript parsers (`msd-ingest`) and text normalization
//! (`msd-normalize`). Each `fuzz_targets/<name>.rs` calls one function here, so the same code
//! runs under libFuzzer (`cargo +nightly fuzz run <name>`) and over the seed files in the stable
//! tests below (`cargo test --lib --no-default-features`).
//!
//! The harnesses check what must hold for any input: no panic, no runaway output, and the
//! invariants the importer relies on (dense segment indexes, timestamps in order after the
//! parsers that repair them, bounded inflate output). A parser may reject input; it may not crash on it.

use msd_ingest::decode::decode_bytes;
use msd_ingest::{docx, json, markdown, srt, txt, untimed, vtt};

/// Bytes fed to any one harness. libFuzzer's default is 4 KiB; seeds are smaller.
pub const MAX_INPUT: usize = 1 << 20;

/// The text a file's bytes decode to, as the importer sees it (`None` when it is not text).
fn text_of(data: &[u8]) -> Option<String> {
    if data.len() > MAX_INPUT {
        return None;
    }
    decode_bytes(data).ok()
}

fn check(outcome: &msd_ingest::IngestOutcome) {
    let t = &outcome.transcript;
    assert!(t.segments.len() <= 200_000, "{} segments", t.segments.len());
    for (i, s) in t.segments.iter().enumerate() {
        assert_eq!(s.idx as usize, i, "segment indexes are dense");
    }
}

/// For the parsers that repair timestamps (`merge::repair_non_monotonic`: TXT, Markdown, JSON):
/// starts never go backwards and no segment ends before it starts (the last one included, since
/// `fill_end_times` ignores a declared duration that is earlier than that segment's start).
fn check_ordered(t: &msd_types::CanonicalTranscript) {
    let mut last = 0u64;
    for s in &t.segments {
        if let Some(start) = s.start_ms {
            assert!(start >= last, "start {start} after {last}");
            last = start;
            if let Some(end) = s.end_ms {
                assert!(
                    end >= start,
                    "segment ends before it starts: {start}..{end}"
                );
            }
        }
    }
}

/// The importer's entry point for a file of any type (detection, then the matching parser).
pub fn ingest_bytes(data: &[u8]) {
    if data.len() > MAX_INPUT {
        return;
    }
    for name in [
        "fuzz.txt",
        "fuzz.md",
        "fuzz.srt",
        "fuzz.vtt",
        "fuzz.json",
        "fuzz.docx",
        "fuzz",
    ] {
        if let Ok(outcome) = msd_ingest::ingest_bytes(name, data) {
            check(&outcome);
        }
    }
    if let Some(text) = text_of(data) {
        if let Ok(outcome) = msd_ingest::ingest_paste(&text, Some("fuzz")) {
            check(&outcome);
        }
    }
}

pub fn txt(data: &[u8]) {
    if let Some(text) = text_of(data) {
        let _ = txt::looks_like_txt(&text);
        check_ordered(&txt::parse_txt("fuzz.txt", &text));
        let _ = untimed::parse_untimed("fuzz.txt", &text);
    }
}

/// The API export layout: `# Title`, a facts line, then `[MM:SS] text` paragraphs.
pub fn markdown_api(data: &[u8]) {
    if let Some(body) = text_of(data) {
        let text = format!("# Fuzz\npublic video · by Fuzz · language en · method captions · duration 00:02:05\n\n{body}");
        assert!(markdown::looks_like_api_markdown(&text));
        check_ordered(&markdown::parse_markdown("transcript-job_fuzz.md", &text));
        check_ordered(&markdown::parse_markdown("transcript-job_fuzz.md", &body));
    }
}

/// The website's "Copy as Markdown" layout: `# Title`, `Platform: … · Duration: …`, then lines.
pub fn markdown_copy(data: &[u8]) {
    if let Some(body) = text_of(data) {
        let text = format!("# Fuzz\nPlatform: Public video · Author: Fuzz · Duration: 2:05 · Language: English · Method: Platform captions\n\n{body}");
        assert!(markdown::looks_like_copy_markdown(&text));
        check_ordered(&markdown::parse_markdown("copy-job_fuzz.md", &text));
    }
}

pub fn srt(data: &[u8]) {
    if let Some(text) = text_of(data) {
        let _ = srt::looks_like_srt(&text);
        let _ = srt::parse_srt("fuzz.srt", &text);
    }
}

pub fn vtt(data: &[u8]) {
    if let Some(text) = text_of(data) {
        let _ = vtt::looks_like_vtt(&text);
        let _ = vtt::parse_vtt("fuzz.vtt", &text);
    }
}

pub fn json(data: &[u8]) {
    if let Some(text) = text_of(data) {
        let _ = json::looks_like_json(&text);
        if let Ok(t) = json::parse_json("rest-job_fuzz.json", &text) {
            check_ordered(&t);
        }
    }
}

/// DOCX and zip: the bounded inflate, the zip directory checks and the document XML reader.
pub fn docx(data: &[u8]) {
    if data.len() > MAX_INPUT {
        return;
    }
    let _ = docx::looks_like_docx(data);
    let _ = docx::looks_like_zip(data);
    let _ = docx::parse_docx("fuzz.docx", data);
    let mut total = 0usize;
    let _ = docx::zip_archive_each(data, 16, 1 << 20, 4 << 20, |_name, entry| {
        if let Ok(bytes) = entry {
            total += bytes.len();
            assert!(bytes.len() <= 1 << 20, "an entry inflated past its cap");
        }
        true
    });
    assert!(total <= 4 << 20, "the archive inflated past its total cap");
}

/// Normalization, tokens, stems and language detection for any text, in both languages.
pub fn normalize(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if text.len() > MAX_INPUT {
        return;
    }
    let language = msd_normalize::detect_language(None, text);
    for lang in [None, Some("en"), Some("el"), Some(language.as_str())] {
        let normalized = msd_normalize::normalize_text(text, lang);
        let tokens = msd_normalize::tokens(&normalized);
        let _ = msd_normalize::stem_all(&tokens, lang);
        let _ = msd_normalize::noise::strip_noise(&normalized);
        for token in tokens.iter().take(64) {
            let _ = msd_normalize::noise::is_stopword(token, lang);
        }
    }
    let _ = msd_normalize::lang::greek_letter_ratio(text);
}

/// One fuzz harness.
pub type Harness = fn(&[u8]);

/// Every harness by target name (the seed tests and `seed-corpus.mjs` use these names).
pub const TARGETS: &[(&str, Harness)] = &[
    ("ingest_bytes", ingest_bytes),
    ("txt", txt),
    ("markdown_api", markdown_api),
    ("markdown_copy", markdown_copy),
    ("srt", srt),
    ("vtt", vtt),
    ("json", json),
    ("docx", docx),
    ("normalize", normalize),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixtures() -> Vec<(String, Vec<u8>)> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../crates/msd-ingest/tests/fixtures/exports");
        let mut out: Vec<_> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .flatten()
            .map(|e| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    std::fs::read(e.path()).unwrap(),
                )
            })
            .collect();
        out.sort();
        assert!(out.len() >= 10, "seed fixtures found in {}", dir.display());
        out
    }

    /// Small hand-made inputs that once tend to break parsers.
    fn edge_cases() -> Vec<Vec<u8>> {
        let mut out: Vec<Vec<u8>> = vec![
            vec![],
            b"\xEF\xBB\xBF".to_vec(),
            b"\xFF\xFE".to_vec(),
            b"\xFE\xFF\x00".to_vec(),
            b"PK\x03\x04".to_vec(),
            b"PK\x05\x06\0\0\0\0\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\0\0".to_vec(),
            b"1\n99:99:99,999 --> 00:00:00,000\nx\n".to_vec(),
            b"WEBVTT\n\n00:00.000 --> \n".to_vec(),
            b"[99999999999999999999:00] Speaker 1: x".to_vec(),
            b"{\"segments\":[{\"start\":-1,\"end\":1e308,\"text\":null}]}".to_vec(),
            "ΣΊΣΥΦΟΣ ς Σ\u{0345}\u{0301}".as_bytes().to_vec(),
            "\u{202E}[00:01] \u{0000}".as_bytes().to_vec(),
        ];
        out.push("[00:01] a\n".repeat(5000).into_bytes());
        out
    }

    #[test]
    fn every_target_runs_over_the_seed_fixtures() {
        let seeds = fixtures();
        for (name, run) in TARGETS {
            for (file, bytes) in &seeds {
                let result = std::panic::catch_unwind(|| run(bytes));
                assert!(result.is_ok(), "{name} panicked on seed {file}");
            }
        }
    }

    #[test]
    fn every_target_survives_edge_cases() {
        for (name, run) in TARGETS {
            for (i, bytes) in edge_cases().iter().enumerate() {
                let result = std::panic::catch_unwind(|| run(bytes));
                assert!(result.is_ok(), "{name} panicked on edge case {i}");
            }
        }
    }

    /// Found by these harnesses on 24 Dec 2026 and fixed in `merge::fill_end_times`: a Markdown
    /// export whose facts line declares a duration shorter than its last timestamp gave a last
    /// segment that ended before it started (JSON exports took the same path).
    #[test]
    fn a_short_declared_duration_never_ends_the_last_segment_before_it_starts() {
        let text = "# Short\npublic video · by Ada · language en · method captions · duration 00:00:05\n\n[00:01] first\n\n[01:00] last\n";
        let t = msd_ingest::markdown::parse_markdown("transcript-job_x.md", text);
        let last = t.segments.last().unwrap();
        assert!(
            last.end_ms.unwrap() >= last.start_ms.unwrap(),
            "{:?}..{:?}",
            last.start_ms,
            last.end_ms
        );
    }

    #[test]
    fn the_seed_fixtures_parse_as_their_own_format() {
        // The harnesses really reach the parsers: each fixture of a format yields segments.
        for (file, bytes) in fixtures() {
            if file.ends_with(".expected.json") {
                continue;
            }
            let outcome =
                msd_ingest::ingest_bytes(&file, &bytes).unwrap_or_else(|e| panic!("{file}: {e}"));
            assert!(
                !outcome.transcript.segments.is_empty(),
                "{file} gave no segments"
            );
        }
    }
}
