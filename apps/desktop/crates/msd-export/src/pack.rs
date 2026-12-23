//! Knowledge pack Markdown for browser-only assistants. Upload warning stays in the UI.

use msd_types::CanonicalTranscript;

pub fn knowledge_pack(transcript: &CanonicalTranscript) -> String {
    let mut out = format!("# {}\n\n", transcript.title);
    out.push_str("Cite timestamps. This pack was exported from MuteScroll Desktop.\n\n");
    for segment in &transcript.segments {
        let stamp = segment
            .start_ms
            .map(|ms| format_stamp(ms))
            .unwrap_or_else(|| format!("¶ {}", segment.idx + 1));
        let speaker = segment.speaker.as_deref().unwrap_or("Speaker 1");
        out.push_str(&format!("[{stamp}] {speaker}: {}\n\n", segment.text));
    }
    out
}

fn format_stamp(ms: u64) -> String {
    let total = ms / 1000;
    let m = total / 60;
    let s = total % 60;
    format!("{m:02}:{s:02}")
}
