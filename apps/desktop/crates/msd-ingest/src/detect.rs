//! Content-first format detection. Extension is only a hint.

use crate::docx::looks_like_docx;
use crate::json::looks_like_json;
use crate::markdown::{looks_like_api_markdown, looks_like_copy_markdown};
use crate::srt::looks_like_srt;
use crate::txt::looks_like_txt;
use crate::vtt::looks_like_vtt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedFormat {
    RestJson,
    ExportJson,
    ApiMarkdown,
    CopyMarkdown,
    Txt,
    Docx,
    Srt,
    Vtt,
    Untimed,
}

pub fn detect_format(file_name: &str, bytes: &[u8], text: Option<&str>) -> DetectedFormat {
    if looks_like_docx(bytes) {
        return DetectedFormat::Docx;
    }
    let Some(text) = text else {
        return DetectedFormat::Untimed;
    };
    let sniff: String = text.chars().take(65_536).collect();
    if looks_like_json(&sniff) {
        if sniff.contains("\"job_id\"") && sniff.contains("\"transcription\"") {
            return DetectedFormat::RestJson;
        }
        if sniff.contains("\"segments\"") {
            return DetectedFormat::ExportJson;
        }
    }
    if looks_like_vtt(&sniff) {
        return DetectedFormat::Vtt;
    }
    if looks_like_srt(&sniff) {
        return DetectedFormat::Srt;
    }
    if looks_like_copy_markdown(&sniff) {
        return DetectedFormat::CopyMarkdown;
    }
    if looks_like_api_markdown(&sniff) {
        return DetectedFormat::ApiMarkdown;
    }
    if looks_like_txt(&sniff) {
        return DetectedFormat::Txt;
    }
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".json") && looks_like_json(&sniff) {
        return DetectedFormat::ExportJson;
    }
    if lower.ends_with(".srt") {
        return DetectedFormat::Srt;
    }
    if lower.ends_with(".vtt") {
        return DetectedFormat::Vtt;
    }
    if lower.ends_with(".md") {
        return DetectedFormat::ApiMarkdown;
    }
    if lower.ends_with(".txt") && looks_like_txt(&sniff) {
        return DetectedFormat::Txt;
    }
    DetectedFormat::Untimed
}
