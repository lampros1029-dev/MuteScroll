//! REST job JSON and export/worker JSON.

use msd_types::{CanonicalSegment, CanonicalTranscript, TimeQuality, UncertainSpan};
use serde_json::Value;

use crate::merge::{
    declared_language, drop_empty, fill_end_times, job_id_from_name, map_speakers,
    plausible_duration, repair_non_monotonic, title_from_name,
};

pub fn looks_like_json(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with('{') || trimmed.starts_with('[')
}

pub fn parse_json(file_name: &str, text: &str) -> Result<CanonicalTranscript, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|err| format!("JSON could not be read: {err}"))?;
    match value.get("status").and_then(Value::as_str) {
        Some("processing") if value.get("transcription").is_none() => {
            return Err("This job is still processing, so it has no transcript yet.".to_string());
        }
        Some("failed") if value.get("transcription").is_none() => {
            return Err("This job failed, so it has no transcript.".to_string());
        }
        _ => {}
    }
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

/// A `Transcription` object: `segments[{start, end, text}]` (seconds) plus metadata.
fn is_export_json(value: &Value) -> bool {
    let Some(segments) = value.get("segments").and_then(Value::as_array) else {
        return false;
    };
    let shaped = segments.iter().all(|segment| {
        segment.get("text").map(Value::is_string).unwrap_or(false)
            && segment.get("start").map(Value::is_number).unwrap_or(false)
    });
    shaped
        && (value.get("metadata").is_some()
            || value.get("source").is_some()
            || value.get("title").is_some()
            || value.get("transcript_text").is_some())
}

/// `{ status, job_id, transcription: Transcription }` from `GET /v1/transcriptions/:job_id`.
fn parse_rest(file_name: &str, value: &Value) -> CanonicalTranscript {
    let transcription = value.get("transcription").cloned().unwrap_or(Value::Null);
    let mut transcript = from_transcription(file_name, &transcription, value);
    transcript.source_format = "rest_json".to_string();
    transcript.format_rank = 1;
    transcript
}

/// The `Transcription` object itself (the `json` export), optionally with D9 enrichment
/// (`job_id`, `created_at`, `metadata.source_url`). Older worker JSON names `metadata` `source`.
fn parse_export(file_name: &str, value: &Value) -> CanonicalTranscript {
    let mut transcript = from_transcription(file_name, value, &Value::Null);
    transcript.source_format = "export_json".to_string();
    transcript.format_rank = 2;
    transcript
}

fn from_transcription(
    file_name: &str,
    transcription: &Value,
    outer: &Value,
) -> CanonicalTranscript {
    let metadata = transcription
        .get("metadata")
        .or_else(|| transcription.get("source"))
        .or_else(|| outer.get("metadata"))
        .cloned()
        .unwrap_or(Value::Null);
    let mut transcript = from_segments(
        file_name,
        transcription
            .get("segments")
            .or_else(|| outer.get("segments")),
        transcription
            .get("uncertain_spans")
            .or_else(|| outer.get("uncertain_spans")),
    );
    let pick = |key: &str| {
        string_field(transcription, key)
            .or_else(|| string_field(&metadata, key))
            .or_else(|| string_field(outer, key))
    };
    transcript.job_id = string_field(outer, "job_id")
        .or_else(|| string_field(transcription, "job_id"))
        .or_else(|| string_field(&metadata, "job_id"))
        .or_else(|| job_id_from_name(file_name));
    transcript.title = string_field(&metadata, "title")
        .or_else(|| string_field(transcription, "title"))
        .unwrap_or_else(|| title_from_name(file_name));
    transcript.language = pick("language").and_then(|v| declared_language(&v));
    transcript.method = pick("method");
    transcript.source_url = string_field(&metadata, "source_url")
        .or_else(|| string_field(transcription, "source_url"))
        .or_else(|| string_field(outer, "source_url"))
        .filter(|url| url.starts_with("https://") || url.starts_with("http://"));
    transcript.creator =
        string_field(&metadata, "author").or_else(|| string_field(&metadata, "creator"));
    transcript.platform = string_field(&metadata, "platform");
    transcript.content_type = string_field(&metadata, "content_type");
    transcript.duration_s = number_field(&metadata, "duration_seconds")
        .or_else(|| number_field(&metadata, "duration"))
        .or_else(|| number_field(transcription, "duration_s"))
        .or_else(|| number_field(transcription, "duration"))
        .filter(|d| *d > 0.0)
        .and_then(plausible_duration);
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
                .trim()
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
    let (mut parsed, _) = drop_empty(parsed);
    attach_uncertain(&mut parsed, &spans, MAX_SPAN_WORK);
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

/// How much text is compared with uncertain spans, in bytes, and what one comparison counts
/// besides the text. A real transcript needs a small part of it; a damaged or crafted file in
/// which every span covers every line would fill the memory, so its later lines get no marks.
const MAX_SPAN_WORK: usize = 1 << 30;
const SPAN_WORK: usize = 1_000;

/// Attach spans by time overlap plus a case-insensitive text match (port of the website's
/// uncertainty mapping). Display text is never rewritten.
fn attach_uncertain(segments: &mut [CanonicalSegment], spans: &[UncertainSpan], mut work: usize) {
    // In order of their start, with the latest end so far, so that a line is compared with the
    // spans around it and not with all of them.
    let mut sorted: Vec<(usize, &UncertainSpan, String)> = spans
        .iter()
        .enumerate()
        .filter(|(_, span)| !span.text.trim().is_empty())
        .map(|(at, span)| (at, span, span.text.to_lowercase()))
        .collect();
    sorted.sort_by(|a, b| a.1.start.total_cmp(&b.1.start));
    let mut latest = f64::NEG_INFINITY;
    let reach: Vec<f64> = sorted
        .iter()
        .map(|(_, span, _)| {
            latest = latest.max(span.end);
            latest
        })
        .collect();
    for segment in segments.iter_mut() {
        let start = segment.start_ms.unwrap_or(0) as f64 / 1000.0;
        let end = segment.end_ms.unwrap_or(segment.start_ms.unwrap_or(0)) as f64 / 1000.0;
        let from = reach.partition_point(|reach| *reach < start);
        let to = sorted.partition_point(|(_, span, _)| span.start <= end);
        let lowered = segment.text.to_lowercase();
        let mut hits: Vec<(usize, &UncertainSpan)> = Vec::new();
        for (at, span, text) in sorted.iter().take(to).skip(from) {
            work = work.saturating_sub(lowered.len() + SPAN_WORK);
            if work == 0 {
                return;
            }
            if span.end >= start && lowered.contains(text.as_str()) {
                hits.push((*at, *span));
            }
        }
        hits.sort_by_key(|(at, _)| *at);
        segment.uncertain = hits.into_iter().map(|(_, span)| span.clone()).collect();
    }
}

fn seconds_to_ms(value: Option<&Value>) -> Option<u64> {
    // A negative or absurd time (the fuzzer sent 1e119) is no time, like an absurd duration.
    let seconds = value.and_then(Value::as_f64).and_then(plausible_duration)?;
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
    fn an_implausible_duration_is_ignored() {
        use crate::merge::{plausible_duration, MAX_DURATION_S};
        assert_eq!(plausible_duration(125.0), Some(125.0));
        assert_eq!(plausible_duration(MAX_DURATION_S + 1.0), None);
        assert_eq!(plausible_duration(-1.0), None);
        assert_eq!(plausible_duration(f64::NAN), None);
        for huge in ["1e308", "604801"] {
            let raw = format!(
                r#"{{"title":"T","metadata":{{"duration_seconds":{huge}}},"segments":[{{"start":1,"text":"Only line."}}]}}"#
            );
            let parsed = parse_json("t.json", &raw).expect("parses");
            assert_eq!(parsed.duration_s, None, "{huge}");
            // The last segment's end comes from its length, never from u64::MAX milliseconds.
            assert!(parsed.segments[0].end_ms.unwrap() < 60_000, "{huge}");
        }
    }

    #[test]
    fn an_absurd_time_is_no_time_and_never_panics() {
        // The fuzzer's crash (desktop-linux, json): `start + extra` overflowed on its huge start.
        for huge in ["144444444444444444444444444444444444444444", "1e308", "-3"] {
            let raw = format!(
                r#"{{"title":"T","segments":[{{"start":1,"end":2,"text":"First."}},{{"start":{huge},"text":"Second."}}]}}"#
            );
            let parsed = parse_json("t.json", &raw).expect("parses");
            assert_eq!(parsed.segments[0].start_ms, Some(1000), "{huge}");
            let last = parsed.segments.last().unwrap();
            assert!(last.text.contains("Second."), "{huge}: the text is kept");
            assert!(last.end_ms.unwrap_or(0) < 60_000, "{huge}");
        }
    }

    #[test]
    fn uncertain_spans_go_to_the_lines_they_overlap_in_file_order() {
        let raw = r#"{"title":"T","segments":[
            {"start":0,"end":4,"text":"We paid 1,250 to ACME."},
            {"start":4,"end":9,"text":"ACME sent 1,250 back."},
            {"start":20,"end":24,"text":"ACME again."}],
            "uncertain_spans":[
            {"start":6,"end":7,"text":"1,250","reason":"b"},
            {"start":1,"end":8,"text":"acme","reason":"a"},
            {"start":2,"end":3,"text":"1,250","reason":"c"},
            {"start":30,"end":31,"text":"ACME","reason":"d"},
            {"start":5,"end":5,"text":" ","reason":"e"}]}"#;
        let parsed = parse_json("t.json", raw).unwrap();
        let reasons: Vec<String> = parsed
            .segments
            .iter()
            .map(|s| {
                s.uncertain
                    .iter()
                    .map(|span| span.reason.as_str())
                    .collect()
            })
            .collect();
        assert_eq!(reasons, ["ac", "ba", ""]);
        assert_eq!(parsed.uncertain_spans.len(), 5);
    }

    #[test]
    fn a_file_in_which_every_span_covers_every_line_stops_in_time() {
        let raw = r#"{"title":"T","segments":[
            {"start":0,"end":9,"text":"a"},{"start":0,"end":9,"text":"a"}],
            "uncertain_spans":[{"start":0,"end":9,"text":"a"},{"start":0,"end":9,"text":"a"}]}"#;
        let mut parsed = parse_json("t.json", raw).unwrap();
        let marks = |t: &CanonicalTranscript| -> Vec<usize> {
            t.segments.iter().map(|s| s.uncertain.len()).collect()
        };
        assert_eq!(marks(&parsed), [2, 2]);
        parsed.segments.iter_mut().for_each(|s| s.uncertain.clear());
        let spans = parsed.uncertain_spans.clone();
        attach_uncertain(&mut parsed.segments, &spans, 3 * (SPAN_WORK + 1));
        assert_eq!(marks(&parsed), [2, 0]);
    }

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
    fn other_json_is_not_a_transcript() {
        let raw = r#"{"title":"x","job_id":"job_1","segments":[{"start_ms":0,"text":"hi"}]}"#;
        assert!(parse_json("x.expected.json", raw).is_err());
    }

    #[test]
    fn parses_the_real_rest_view() {
        let raw = r#"{"status":"completed","job_id":"job_0f1e2d3c-4b5a-4968-8776-655443322110",
            "transcription":{"metadata":{"platform":"youtube","content_type":"video","title":"Talk",
            "author":"Ada","duration_seconds":125,"source_url":"https://youtu.be/x"},
            "language":"en","method":"captions","transcript_text":"[00:00] Hi",
            "segments":[{"start":0,"end":4.2,"speaker":null,"text":"Hi 1,250"}],
            "uncertain_spans":[{"start":0.5,"end":1,"text":"1,250","reason":"low_confidence"}]}}"#;
        let parsed = parse_json("x.json", raw).unwrap();
        assert_eq!(parsed.title, "Talk");
        assert_eq!(parsed.creator.as_deref(), Some("Ada"));
        assert_eq!(parsed.duration_s, Some(125.0));
        assert_eq!(parsed.source_url.as_deref(), Some("https://youtu.be/x"));
        assert_eq!(parsed.language.as_deref(), Some("en"));
        assert_eq!(parsed.method.as_deref(), Some("captions"));
        assert_eq!(parsed.platform.as_deref(), Some("youtube"));
        assert_eq!(parsed.segments[0].uncertain.len(), 1);
        assert_eq!(parsed.segments[0].text, "Hi 1,250");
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
