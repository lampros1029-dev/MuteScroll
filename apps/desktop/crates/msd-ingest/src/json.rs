//! REST job JSON and export/worker JSON.

use msd_types::{CanonicalSegment, CanonicalTranscript, TimeQuality, UncertainSpan};
use serde_json::Value;

use crate::merge::{
    drop_empty, fill_end_times, job_id_from_name, map_speakers, repair_non_monotonic,
    title_from_name,
};

pub fn looks_like_json(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with('{') || trimmed.starts_with('[')
}

pub fn parse_json(file_name: &str, text: &str) -> Result<CanonicalTranscript, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|err| format!("JSON could not be read: {err}"))?;
    if is_rest_job(&value) {
        return Ok(parse_rest(file_name, &value));
    }
    if is_export_json(&value) {
        return Ok(parse_export(file_name, &value));
    }
    Err("JSON is not a MuteScroll transcript.".to_string())
}

fn is_rest_job(value: &Value) -> bool {
    value.get("job_id").is_some() && value.get("transcription").is_some()
}

fn is_export_json(value: &Value) -> bool {
    value.get("segments").and_then(Value::as_array).is_some()
        && (value.get("metadata").is_some()
            || value.get("source").is_some()
            || value.get("title").is_some())
}

fn parse_rest(file_name: &str, value: &Value) -> CanonicalTranscript {
    let transcription = value.get("transcription").cloned().unwrap_or(Value::Null);
    let metadata = value.get("metadata").cloned().unwrap_or(Value::Null);
    let mut transcript = from_segments(
        file_name,
        transcription
            .get("segments")
            .or_else(|| value.get("segments")),
        transcription
            .get("uncertain_spans")
            .or_else(|| value.get("uncertain_spans")),
    );
    transcript.source_format = "rest_json".to_string();
    transcript.format_rank = 1;
    transcript.job_id = string_field(value, "job_id").or_else(|| job_id_from_name(file_name));
    transcript.title = string_field(value, "title")
        .or_else(|| string_field(&metadata, "title"))
        .unwrap_or_else(|| title_from_name(file_name));
    transcript.language =
        string_field(value, "language").or_else(|| string_field(&metadata, "language"));
    transcript.method = string_field(value, "method").or_else(|| string_field(&metadata, "method"));
    transcript.source_url =
        string_field(&metadata, "source_url").or_else(|| string_field(value, "source_url"));
    transcript.creator =
        string_field(&metadata, "author").or_else(|| string_field(&metadata, "creator"));
    transcript.platform = string_field(&metadata, "platform");
    transcript.content_type = string_field(&metadata, "content_type");
    transcript.duration_s = number_field(value, "duration_s")
        .or_else(|| number_field(&metadata, "duration"))
        .or_else(|| number_field(&transcription, "duration"));
    fill_end_times(&mut transcript.segments, transcript.duration_s);
    transcript
}

fn parse_export(file_name: &str, value: &Value) -> CanonicalTranscript {
    let metadata = value
        .get("metadata")
        .or_else(|| value.get("source"))
        .cloned()
        .unwrap_or(Value::Null);
    let mut transcript = from_segments(
        file_name,
        value.get("segments"),
        value.get("uncertain_spans"),
    );
    transcript.source_format = "export_json".to_string();
    transcript.format_rank = 2;
    transcript.job_id = string_field(value, "job_id")
        .or_else(|| string_field(&metadata, "job_id"))
        .or_else(|| job_id_from_name(file_name));
    transcript.title = string_field(value, "title")
        .or_else(|| string_field(&metadata, "title"))
        .unwrap_or_else(|| title_from_name(file_name));
    transcript.creator =
        string_field(&metadata, "author").or_else(|| string_field(value, "author"));
    transcript.language =
        string_field(&metadata, "language").or_else(|| string_field(value, "language"));
    transcript.method = string_field(&metadata, "method").or_else(|| string_field(value, "method"));
    transcript.source_url =
        string_field(&metadata, "source_url").or_else(|| string_field(value, "source_url"));
    transcript.platform = string_field(&metadata, "platform");
    transcript.content_type = string_field(&metadata, "content_type");
    transcript.duration_s =
        number_field(&metadata, "duration").or_else(|| number_field(value, "duration"));
    fill_end_times(&mut transcript.segments, transcript.duration_s);
    transcript
}

fn from_segments(
    file_name: &str,
    segments: Option<&Value>,
    uncertain: Option<&Value>,
) -> CanonicalTranscript {
    let spans = parse_uncertain(uncertain);
    let mut parsed = Vec::new();
    if let Some(Value::Array(items)) = segments {
        for item in items {
            let text = item
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let start_ms = seconds_to_ms(item.get("start"));
            let end_ms = seconds_to_ms(item.get("end"));
            let speaker = item
                .get("speaker")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            parsed.push(CanonicalSegment {
                idx: parsed.len() as u32,
                start_ms,
                end_ms,
                speaker,
                text,
                time_quality: if start_ms.is_some() {
                    TimeQuality::Exact
                } else {
                    TimeQuality::None
                },
                uncertain: Vec::new(),
            });
        }
    }
    attach_uncertain(&mut parsed, &spans);
    let (mut parsed, _) = drop_empty(parsed);
    repair_non_monotonic(&mut parsed);
    map_speakers(&mut parsed);
    CanonicalTranscript {
        schema_v: 1,
        title: title_from_name(file_name),
        creator: None,
        language: None,
        method: None,
        source_url: None,
        job_id: job_id_from_name(file_name),
        platform: None,
        content_type: None,
        duration_s: None,
        source_format: "json".to_string(),
        format_rank: 2,
        segments: parsed,
        uncertain_spans: spans,
    }
}

fn parse_uncertain(value: Option<&Value>) -> Vec<UncertainSpan> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            Some(UncertainSpan {
                start: item.get("start").and_then(Value::as_f64).unwrap_or(0.0),
                end: item.get("end").and_then(Value::as_f64).unwrap_or(0.0),
                text: item.get("text").and_then(Value::as_str)?.to_string(),
                reason: item
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("uncertain")
                    .to_string(),
            })
        })
        .collect()
}

fn attach_uncertain(segments: &mut [CanonicalSegment], spans: &[UncertainSpan]) {
    for segment in segments.iter_mut() {
        let start = segment.start_ms.unwrap_or(0) as f64 / 1000.0;
        let end = segment.end_ms.unwrap_or(segment.start_ms.unwrap_or(0)) as f64 / 1000.0;
        for span in spans {
            let overlap = span.start < end && span.end > start;
            let text_hit = segment
                .text
                .to_lowercase()
                .contains(&span.text.to_lowercase());
            if overlap || text_hit {
                segment.uncertain.push(span.clone());
            }
        }
    }
}

fn seconds_to_ms(value: Option<&Value>) -> Option<u64> {
    let seconds = value.and_then(Value::as_f64)?;
    if seconds < 0.0 {
        return None;
    }
    Some((seconds * 1000.0).round() as u64)
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(ToOwned::to_owned)
}

fn number_field(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_export_json_segments() {
        let raw = r#"{
            "title": "Interview",
            "metadata": { "language": "en", "source_url": "https://example.test/watch" },
            "segments": [
                { "start": 1.0, "end": 2.5, "speaker": null, "text": "We kept the words." }
            ]
        }"#;
        let parsed = parse_json("clip.json", raw).unwrap();
        assert_eq!(parsed.title, "Interview");
        assert_eq!(parsed.segments[0].start_ms, Some(1000));
        assert_eq!(parsed.segments[0].end_ms, Some(2500));
        assert_eq!(parsed.language.as_deref(), Some("en"));
    }

    #[test]
    fn parses_rest_job_json() {
        let raw = r#"{
            "status": "done",
            "job_id": "job_aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
            "transcription": {
                "segments": [{ "start": 0.0, "end": 1.0, "text": "Hello" }]
            }
        }"#;
        let parsed = parse_json("job.json", raw).unwrap();
        assert_eq!(parsed.format_rank, 1);
        assert_eq!(
            parsed.job_id.as_deref(),
            Some("job_aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee")
        );
    }
}
