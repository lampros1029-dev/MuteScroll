//! Transcript ingest: decode, detect, parse, QA. Display text is never rewritten.

pub mod decode;
pub mod detect;
pub mod docx;
pub mod json;
pub mod markdown;
pub mod merge;
pub mod qa;
pub mod srt;
pub mod txt;
pub mod untimed;
pub mod vtt;

use msd_normalize::detect_language;
use msd_types::{CanonicalTranscript, IngestReport};

use crate::decode::decode_bytes;
use crate::detect::{detect_format, DetectedFormat};
use crate::docx::parse_docx;
use crate::json::parse_json;
use crate::markdown::parse_markdown;
use crate::merge::MAX_SEGMENTS;
use crate::qa::build_report;
use crate::srt::parse_srt;
use crate::txt::parse_txt;
use crate::untimed::parse_untimed;
use crate::vtt::parse_vtt;

#[derive(Debug, Clone)]
pub struct IngestOutcome {
    pub transcript: CanonicalTranscript,
    pub report: IngestReport,
}

pub fn ingest_bytes(file_name: &str, bytes: &[u8]) -> Result<IngestOutcome, String> {
    if detect_format(file_name, bytes, None) == DetectedFormat::Docx {
        let mut transcript = parse_docx(file_name, bytes)?;
        finish_language(&mut transcript);
        reject_if_too_many(&transcript)?;
        let report = build_report(&transcript, 0, 0, None);
        return Ok(IngestOutcome { transcript, report });
    }

    let text = decode_bytes(bytes).map_err(|err| err.reason)?;
    let format = detect_format(file_name, bytes, Some(&text));
    let mut transcript = match format {
        DetectedFormat::RestJson | DetectedFormat::ExportJson => parse_json(file_name, &text)?,
        DetectedFormat::ApiMarkdown | DetectedFormat::CopyMarkdown => {
            parse_markdown(file_name, &text)
        }
        DetectedFormat::Txt => parse_txt(file_name, &text),
        DetectedFormat::Srt => parse_srt(file_name, &text),
        DetectedFormat::Vtt => parse_vtt(file_name, &text),
        DetectedFormat::Docx => parse_docx(file_name, bytes)?,
        DetectedFormat::Untimed => parse_untimed(file_name, &text),
    };
    finish_language(&mut transcript);
    reject_if_too_many(&transcript)?;
    if transcript.segments.is_empty() {
        return Err("No transcript lines were found in this file.".to_string());
    }
    let report = build_report(&transcript, 0, 0, None);
    Ok(IngestOutcome { transcript, report })
}

/// Pasted text: timestamped lines become a TXT transcript, anything else untimed paragraphs.
/// `title` replaces the detected title when given.
pub fn ingest_paste(text: &str, title: Option<&str>) -> Result<IngestOutcome, String> {
    if text.trim().is_empty() {
        return Err("Paste some transcript text first.".to_string());
    }
    let mut outcome = ingest_bytes("paste.txt", text.as_bytes())?;
    if let Some(title) = title.map(str::trim).filter(|t| !t.is_empty()) {
        outcome.transcript.title = title.chars().take(200).collect();
    }
    if outcome.transcript.source_format == "untimed" {
        outcome.transcript.source_format = "paste".to_string();
    }
    outcome.report.format = outcome.transcript.source_format.clone();
    Ok(outcome)
}

fn finish_language(transcript: &mut CanonicalTranscript) {
    if transcript.language.is_none() {
        transcript.language = Some(detect_language(None, &transcript.joined_text()));
    }
}

fn reject_if_too_many(transcript: &CanonicalTranscript) -> Result<(), String> {
    if transcript.segments.len() > MAX_SEGMENTS {
        Err("This file has more than 50,000 segments.".to_string())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ingest_txt_bytes() {
        let outcome = ingest_bytes(
            "clip.txt",
            b"[00:01] We kept the words as they were said.\n[00:05] Search finds the moment.\n",
        )
        .unwrap();
        assert_eq!(outcome.transcript.segments.len(), 2);
        assert_eq!(outcome.report.format, "txt");
        assert_eq!(
            outcome.transcript.segments[0].text,
            "We kept the words as they were said."
        );
    }

    #[test]
    fn paste_gets_a_title_and_format() {
        let outcome = ingest_paste("First paragraph.\n\nSecond.", Some("My notes")).unwrap();
        assert_eq!(outcome.transcript.title, "My notes");
        assert_eq!(outcome.transcript.source_format, "paste");
        assert!(ingest_paste("   ", None).is_err());
        let timed = ingest_paste("[00:01] Hi.\n[00:03] There.", None).unwrap();
        assert_eq!(timed.transcript.source_format, "txt");
        assert!(timed.transcript.title.starts_with("Transcript from "));
    }

    #[test]
    fn processing_and_failed_jobs_explain_themselves() {
        let err =
            ingest_bytes("j.json", br#"{"status":"processing","job_id":"job_x"}"#).unwrap_err();
        assert!(err.contains("still processing"));
    }

    #[test]
    fn ingest_json_keeps_numbers() {
        let raw = br#"{
            "metadata": { "language": "el" },
            "segments": [{ "start": 0.0, "end": 1.2, "text": "cost 3,5% and 1.000 euro" }]
        }"#;
        let outcome = ingest_bytes("clip.json", raw).unwrap();
        assert_eq!(
            outcome.transcript.segments[0].text,
            "cost 3,5% and 1.000 euro"
        );
    }
}
