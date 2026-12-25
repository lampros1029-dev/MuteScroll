//! Local logs only. INFO never contains transcript text, questions, answers, or tokens, and every
//! line passes through [`Redactor`] before it reaches the disk (`%USERPROFILE%` becomes `~`).
//! Daily files `app.YYYY-MM-DD.log`, kept for 7 days or 50 MB in total. Nothing uploads.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::level_filters::LevelFilter;
use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::fmt::MakeWriter;

use crate::redact::Redactor;

pub const MAX_FILES: usize = 7;
pub const MAX_BYTES: u64 = 50 * 1024 * 1024;
const LOG_PREFIX: &str = "app";
const LOG_SUFFIX: &str = "log";

/// Redact one line with an explicit profile folder (kept for callers that do not hold a
/// [`Redactor`]).
pub fn redact_line(line: &str, user_profile: Option<&str>) -> String {
    Redactor::new(user_profile, None).redact(line)
}

pub fn rotation_limits() -> (usize, u64) {
    (MAX_FILES, MAX_BYTES)
}

pub fn crash_file_name(unix_ts: u64) -> String {
    format!("crash-{unix_ts}.txt")
}

/// Keeps the background log writer alive; drop it last (it flushes pending lines).
pub struct LogGuard {
    _worker: WorkerGuard,
}

/// Shared byte budget so one runaway day cannot grow past [`MAX_BYTES`].
#[derive(Clone)]
pub struct RedactingMakeWriter {
    inner: NonBlocking,
    redactor: Arc<Redactor>,
    written: Arc<AtomicU64>,
    budget: u64,
    warned: Arc<AtomicBool>,
}

pub struct RedactingWriter {
    inner: NonBlocking,
    redactor: Arc<Redactor>,
    written: Arc<AtomicU64>,
    budget: u64,
    warned: Arc<AtomicBool>,
}

impl Write for RedactingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        let redacted = self.redactor.redact(&text);
        let len = redacted.len() as u64;
        let before = self.written.fetch_add(len, Ordering::Relaxed);
        if before + len > self.budget {
            if !self.warned.swap(true, Ordering::Relaxed) {
                let _ = self
                    .inner
                    .write_all(b"Log size limit reached; later lines are not kept.\n");
            }
            return Ok(buf.len());
        }
        self.inner.write_all(redacted.as_bytes())?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<'a> MakeWriter<'a> for RedactingMakeWriter {
    type Writer = RedactingWriter;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter {
            inner: self.inner.clone(),
            redactor: self.redactor.clone(),
            written: self.written.clone(),
            budget: self.budget,
            warned: self.warned.clone(),
        }
    }
}

/// Build the subscriber without installing it (tests use `tracing::subscriber::with_default`).
pub fn build_subscriber(
    logs_dir: &Path,
    debug: bool,
    redactor: Redactor,
) -> Result<(impl tracing::Subscriber + Send + Sync, LogGuard), String> {
    fs::create_dir_all(logs_dir).map_err(|err| err.to_string())?;
    let kept = prune_logs(logs_dir, MAX_FILES, MAX_BYTES)?;
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(LOG_PREFIX)
        .filename_suffix(LOG_SUFFIX)
        .max_log_files(MAX_FILES)
        .build(logs_dir)
        .map_err(|err| err.to_string())?;
    let (inner, worker) = tracing_appender::non_blocking(appender);
    let writer = RedactingMakeWriter {
        inner,
        redactor: Arc::new(redactor),
        written: Arc::new(AtomicU64::new(kept)),
        budget: MAX_BYTES,
        warned: Arc::new(AtomicBool::new(false)),
    };
    let level = if debug {
        LevelFilter::DEBUG
    } else {
        LevelFilter::INFO
    };
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(level)
        .with_target(true)
        .with_writer(writer)
        .finish();
    Ok((subscriber, LogGuard { _worker: worker }))
}

/// Install the process-wide logger. Returns the guard to keep until exit.
pub fn init_logging(logs_dir: &Path, debug: bool) -> Result<LogGuard, String> {
    let (subscriber, guard) = build_subscriber(logs_dir, debug, Redactor::from_env())?;
    tracing::subscriber::set_global_default(subscriber).map_err(|err| err.to_string())?;
    Ok(guard)
}

/// Delete the oldest log files until at most `max_files` remain and they total at most
/// `max_bytes`. Returns the bytes still kept.
pub fn prune_logs(logs_dir: &Path, max_files: usize, max_bytes: u64) -> Result<u64, String> {
    let mut files = log_files(logs_dir)?;
    let mut total: u64 = files.iter().map(|(_, size)| *size).sum();
    while !files.is_empty() && (files.len() > max_files || total > max_bytes) {
        let (oldest, size) = files.remove(0);
        if fs::remove_file(&oldest).is_ok() {
            total = total.saturating_sub(size);
        }
    }
    Ok(total)
}

/// App log files, oldest first (names sort by date).
pub fn log_files(logs_dir: &Path) -> Result<Vec<(PathBuf, u64)>, String> {
    if !logs_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files: Vec<(PathBuf, u64)> = fs::read_dir(logs_dir)
        .map_err(|err| err.to_string())?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                (name.starts_with("app.") || name.starts_with("app-") || name.starts_with("mcp"))
                    && name.ends_with(".log")
            })
        })
        .map(|entry| {
            let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            (entry.path(), size)
        })
        .collect();
    files.sort();
    Ok(files)
}

/// Crash files, oldest first.
pub fn crash_files(logs_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(logs_dir) else {
        return Vec::new();
    };
    let mut files: Vec<(u64, PathBuf)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            let ts = name
                .strip_prefix("crash-")?
                .strip_suffix(".txt")?
                .parse::<u64>()
                .ok()?;
            Some((ts, entry.path()))
        })
        .collect();
    files.sort();
    files.into_iter().map(|(_, path)| path).collect()
}

/// Write `logs\crash-<ts>.txt` (version, message, backtrace; redacted; no transcript text).
pub fn write_crash_text(
    logs_dir: &Path,
    version: &str,
    message: &str,
    redactor: &Redactor,
) -> Result<PathBuf, String> {
    fs::create_dir_all(logs_dir).map_err(|err| err.to_string())?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let path = logs_dir.join(crash_file_name(ts));
    let body = format!(
        "MuteScroll Desktop {version}\nOS: {} {}\n\n{}\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        redactor.redact(message)
    );
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|err| err.to_string())?;
    file.write_all(body.as_bytes())
        .map_err(|err| err.to_string())?;
    // Keep the newest 20 crash files.
    let crashes = crash_files(logs_dir);
    if crashes.len() > 20 {
        for old in &crashes[..crashes.len() - 20] {
            let _ = fs::remove_file(old);
        }
    }
    Ok(path)
}

/// Install a panic hook that writes a crash file, then runs the previous hook.
pub fn install_panic_hook(logs_dir: PathBuf, version: String) {
    let previous = std::panic::take_hook();
    let redactor = Redactor::from_env();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panic".to_string());
        let location = info
            .location()
            .map(|loc| format!("{}:{}", loc.file(), loc.line()))
            .unwrap_or_default();
        let thread = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
        let backtrace = std::backtrace::Backtrace::force_capture();
        let message =
            format!("panic on thread {thread} at {location}\n{payload}\n\nBacktrace:\n{backtrace}");
        tracing::error!(target: "crash", "panic at {location}");
        let _ = write_crash_text(&logs_dir, &version, &message, &redactor);
        // A panic is a crash for the crash-loop counter (plan 7.5).
        crate::safemode::record_crash();
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "msd-diag-{name}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn redact_line_keeps_the_old_entry_point() {
        assert_eq!(
            redact_line(r"opened C:\Users\Ada\logs", Some(r"C:\Users\Ada")),
            r"opened ~\logs"
        );
    }

    #[test]
    fn subscriber_writes_redacted_daily_file() {
        let dir = scratch("log");
        let redactor = Redactor::new(Some(r"C:\Users\Ada"), Some("Ada"));
        let (subscriber, guard) = build_subscriber(&dir, false, redactor).unwrap();
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(path = r"C:\Users\Ada\data", "opened library");
            tracing::info!("llama-server --api-key secret123 started");
            tracing::debug!("debug lines are off by default");
        });
        drop(guard);
        let files = log_files(&dir).unwrap();
        assert_eq!(files.len(), 1);
        let name = files[0]
            .0
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        assert!(name.starts_with("app.") && name.ends_with(".log"), "{name}");
        let body = fs::read_to_string(&files[0].0).unwrap();
        assert!(body.contains("opened library"));
        assert!(body.contains("~"), "{body}");
        assert!(!body.contains("Ada"));
        assert!(!body.contains("secret123"));
        assert!(!body.contains("debug lines"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn prune_keeps_seven_files_and_the_byte_cap() {
        let dir = scratch("prune");
        for day in 1..=10 {
            fs::write(
                dir.join(format!("app.2026-12-{day:02}.log")),
                vec![b'x'; 100],
            )
            .unwrap();
        }
        fs::write(dir.join("crash-1.txt"), "keep").unwrap();
        let kept = prune_logs(&dir, 7, 10_000).unwrap();
        assert_eq!(kept, 700);
        let names: Vec<String> = log_files(&dir)
            .unwrap()
            .into_iter()
            .map(|(p, _)| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names.len(), 7);
        assert_eq!(names[0], "app.2026-12-04.log");
        let kept = prune_logs(&dir, 7, 250).unwrap();
        assert_eq!(kept, 200);
        assert!(dir.join("crash-1.txt").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn panic_hook_writes_a_crash_file() {
        let dir = scratch("hook");
        install_panic_hook(dir.clone(), "0.1.0".to_string());
        let result = std::thread::Builder::new()
            .name("msd-test-panic".into())
            .spawn(|| panic!("boom while opening the library"))
            .unwrap()
            .join();
        // Back to the default hook so other tests print as usual.
        let _ = std::panic::take_hook();
        assert!(result.is_err());
        let crashes = crash_files(&dir);
        assert_eq!(crashes.len(), 1);
        let body = fs::read_to_string(&crashes[0]).unwrap();
        assert!(body.starts_with("MuteScroll Desktop 0.1.0"));
        assert!(body.contains("panic on thread msd-test-panic"));
        assert!(body.contains("boom while opening the library"));
        assert!(body.contains("Backtrace:"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn crash_file_is_redacted() {
        let dir = scratch("crash");
        let redactor = Redactor::new(Some(r"C:\Users\Ada"), Some("Ada"));
        let path = write_crash_text(
            &dir,
            "0.1.0",
            r#"panic at C:\Users\Ada\x.rs text: "secret words""#,
            &redactor,
        )
        .unwrap();
        let body = fs::read_to_string(path).unwrap();
        assert!(body.starts_with("MuteScroll Desktop 0.1.0"));
        assert!(!body.contains("Ada"));
        assert!(!body.contains("secret words"));
        assert_eq!(crash_files(&dir).len(), 1);
        let _ = fs::remove_dir_all(dir);
    }
}
