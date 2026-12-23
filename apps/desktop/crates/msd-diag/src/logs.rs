//! Local logs only. INFO never contains transcript text, questions, answers, or tokens.
//! `%USERPROFILE%` is rewritten to `~`. Nothing uploads.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_FILES: usize = 7;
const MAX_BYTES: usize = 50 * 1024 * 1024;

pub fn redact_line(line: &str, user_profile: Option<&str>) -> String {
    let mut out = line.to_string();
    if let Some(profile) = user_profile {
        if !profile.is_empty() {
            out = out.replace(profile, "~");
            out = out.replace(&profile.replace('\\', "/"), "~");
        }
    }
    for needle in ["api_key", "token", "password", "authorization"] {
        if out.to_ascii_lowercase().contains(needle) {
            return "[redacted]".to_string();
        }
    }
    out
}

pub fn rotation_limits() -> (usize, usize) {
    (MAX_FILES, MAX_BYTES)
}

pub fn crash_file_name(unix_ts: u64) -> String {
    format!("crash-{unix_ts}.txt")
}

pub fn log_file_name(yyyymmdd: &str) -> String {
    format!("app-{yyyymmdd}.log")
}

/// Append one redacted INFO line to `logs\app-YYYYMMDD.log`.
pub fn append_info(
    logs_dir: &Path,
    line: &str,
    user_profile: Option<&str>,
) -> Result<PathBuf, String> {
    fs::create_dir_all(logs_dir).map_err(|err| err.to_string())?;
    prune_logs(logs_dir)?;
    let path = logs_dir.join(log_file_name(&today_stamp()));
    let redacted = redact_line(line, user_profile);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|err| err.to_string())?;
    writeln!(file, "{redacted}").map_err(|err| err.to_string())?;
    Ok(path)
}

pub fn write_crash_text(
    logs_dir: &Path,
    version: &str,
    message: &str,
    user_profile: Option<&str>,
) -> Result<PathBuf, String> {
    fs::create_dir_all(logs_dir).map_err(|err| err.to_string())?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let path = logs_dir.join(crash_file_name(ts));
    let body = format!(
        "MuteScroll Desktop {version}\n{}\n",
        redact_line(message, user_profile)
    );
    fs::write(&path, body).map_err(|err| err.to_string())?;
    Ok(path)
}

fn prune_logs(logs_dir: &Path) -> Result<(), String> {
    let mut files: Vec<_> = fs::read_dir(logs_dir)
        .map_err(|err| err.to_string())?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("app-") && name.ends_with(".log"))
        })
        .collect();
    files.sort_by_key(|entry| entry.file_name());
    let mut total = 0usize;
    for entry in &files {
        total += entry
            .metadata()
            .map(|meta| meta.len() as usize)
            .unwrap_or(0);
    }
    while files.len() > MAX_FILES || total > MAX_BYTES {
        let Some(oldest) = files.first() else {
            break;
        };
        total = total.saturating_sub(
            oldest
                .metadata()
                .map(|meta| meta.len() as usize)
                .unwrap_or(0),
        );
        let _ = fs::remove_file(oldest.path());
        files.remove(0);
    }
    Ok(())
}

fn today_stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    // Civil date from Unix days is enough for a local file name.
    let days = secs / 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    format!("{year:04}{month:02}{day:02}")
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year as i32, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_profile_and_secrets() {
        let line = r"C:\Users\Ada\MuteScroll failed token=abc";
        assert_eq!(redact_line(line, Some(r"C:\Users\Ada")), "[redacted]");
        assert_eq!(
            redact_line(r"opened C:\Users\Ada\logs", Some(r"C:\Users\Ada")),
            r"opened ~\logs"
        );
    }

    #[test]
    fn writes_redacted_log_line() {
        let dir = std::env::temp_dir().join(format!("msd-diag-{}", today_stamp()));
        let path = append_info(&dir, r"opened C:\Users\Ada\logs", Some(r"C:\Users\Ada")).unwrap();
        let body = std::fs::read_to_string(path).unwrap();
        assert!(body.contains(r"opened ~\logs"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
