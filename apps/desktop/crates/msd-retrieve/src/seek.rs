//! Seek URLs stay on the host check already used by the website. Unknown hosts open the in-app reader.

pub fn in_app_seek(transcript_id: &str, start_ms: Option<u64>) -> String {
    let seconds = start_ms.unwrap_or(0) / 1000;
    format!("mutescroll-desktop://open?transcript={transcript_id}&t={seconds}")
}
