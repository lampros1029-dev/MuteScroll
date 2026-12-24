//! Diagnostics file (D20 override): a zip that stays on this PC.
//!
//! Nothing uploads and nothing opens mail. Help opens the diagnostics folder so the user can
//! decide what to do with the file. Every text entry passes through [`Redactor`].

use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::logs::{crash_files, log_files};
use crate::redact::Redactor;

/// Newest diagnostics files kept in the folder.
const KEEP_BUNDLES: usize = 10;
/// Largest tail of one log file that goes into the zip.
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

pub struct DiagFile {
    pub name: String,
    pub body: String,
}

pub fn preview_notes(files: &[DiagFile]) -> Vec<String> {
    files
        .iter()
        .map(|file| format!("{} ({} bytes)", file.name, file.body.len()))
        .collect()
}

/// What the shell knows at the moment the user asks for a diagnostics file.
pub struct DiagBundleInput<'a> {
    pub app_version: &'a str,
    /// Sections gathered by the app (hardware, components, settings summary, assistants,
    /// connection counts, self-test notes). Values are redacted again before writing.
    pub report: Value,
    pub logs_dir: &'a Path,
    /// How many of the newest log files to include (the plan says 3).
    pub max_logs: usize,
    /// The user ticked "Include crash files (a crash file may contain text from my transcripts)":
    /// the newest local minidumps (`crash-*.dmp`) go in as they are. Off by default.
    pub include_crash_dumps: bool,
}

/// Largest dump that goes into the zip.
const MAX_DUMP_BYTES: u64 = 64 * 1024 * 1024;
/// Other local files in `logs\` that go in (redacted): the runtime's start-check log and its
/// GPU incident list (group RT).
const EXTRA_LOG_FILES: [&str; 2] = ["runtime.log", "gpu-incidents.json"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagBundle {
    pub path: PathBuf,
    /// Entry names, for the preview the UI shows.
    pub entries: Vec<String>,
    pub bytes: u64,
}

/// Write `diagnostics-YYYYMMDD-HHMMSS.zip` into `dest_dir` and prune old ones.
pub fn write_diagnostics_zip(
    dest_dir: &Path,
    input: &DiagBundleInput<'_>,
    redactor: &Redactor,
) -> Result<DiagBundle, String> {
    fs::create_dir_all(dest_dir).map_err(|err| err.to_string())?;
    let stamp = timestamp_name();
    let path = unique_path(dest_dir, &format!("diagnostics-{stamp}"), "zip");
    let partial = path.with_extension("zip.partial");
    let mut entries = Vec::new();
    {
        let file = fs::File::create(&partial).map_err(|err| err.to_string())?;
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        let readme = "MuteScroll Desktop diagnostics\n\n\
            This file stays on your PC. Nothing was uploaded and no mail was sent.\n\
            Transcript text, questions, answers, keys and your Windows user name were removed.\n";
        add(
            &mut zip,
            options,
            "README.txt",
            readme.as_bytes(),
            &mut entries,
        )?;

        let report = json!({
            "app_version": input.app_version,
            "created_unix": now_secs(),
            "os": {
                "family": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "windows_version": crate::system::windows_version()
                    .map(|(major, minor, build)| format!("{major}.{minor}.{build}")),
            },
            "app": input.report,
        });
        let report_text = serde_json::to_string_pretty(&report).map_err(|err| err.to_string())?;
        add(
            &mut zip,
            options,
            "report.json",
            redactor.redact(&report_text).as_bytes(),
            &mut entries,
        )?;

        let logs = log_files(input.logs_dir)?;
        let skip = logs.len().saturating_sub(input.max_logs);
        for (log, _) in logs.into_iter().skip(skip) {
            let name = log
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "app.log".into());
            let text = read_tail(&log, MAX_LOG_BYTES)?;
            let redacted: String = text
                .lines()
                .map(|line| redactor.redact(line))
                .collect::<Vec<_>>()
                .join("\n");
            add(
                &mut zip,
                options,
                &format!("logs/{name}"),
                redacted.as_bytes(),
                &mut entries,
            )?;
        }

        let crashes = crash_files(input.logs_dir);
        let skip = crashes.len().saturating_sub(5);
        for crash in crashes.into_iter().skip(skip) {
            let name = crash
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "crash.txt".into());
            let text = read_tail(&crash, MAX_LOG_BYTES)?;
            add(
                &mut zip,
                options,
                &format!("crashes/{name}"),
                redactor.redact(&text).as_bytes(),
                &mut entries,
            )?;
        }
        for extra in EXTRA_LOG_FILES {
            let path = input.logs_dir.join(extra);
            if !path.is_file() {
                continue;
            }
            let text = read_tail(&path, MAX_LOG_BYTES)?;
            let redacted: String = text
                .lines()
                .map(|line| redactor.redact(line))
                .collect::<Vec<_>>()
                .join("\n");
            add(
                &mut zip,
                options,
                &format!("logs/{extra}"),
                redacted.as_bytes(),
                &mut entries,
            )?;
        }
        if input.include_crash_dumps {
            // Binary files cannot be redacted; they go in only after the user's explicit yes.
            for dump in crate::crashdump::dump_files(input.logs_dir) {
                let size = fs::metadata(&dump).map(|m| m.len()).unwrap_or(0);
                if size == 0 || size > MAX_DUMP_BYTES {
                    continue;
                }
                let name = dump
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "crash.dmp".into());
                let bytes = fs::read(&dump).map_err(|err| err.to_string())?;
                add(
                    &mut zip,
                    options,
                    &format!("crashes/{name}"),
                    &bytes,
                    &mut entries,
                )?;
            }
        }
        let mut file = zip.finish().map_err(|err| err.to_string())?;
        file.flush().map_err(|err| err.to_string())?;
        file.sync_all().map_err(|err| err.to_string())?;
    }
    fs::rename(&partial, &path).map_err(|err| err.to_string())?;
    prune_bundles(dest_dir, KEEP_BUNDLES);
    let bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    Ok(DiagBundle {
        path,
        entries,
        bytes,
    })
}

fn add(
    zip: &mut ZipWriter<fs::File>,
    options: SimpleFileOptions,
    name: &str,
    body: &[u8],
    entries: &mut Vec<String>,
) -> Result<(), String> {
    zip.start_file(name, options)
        .map_err(|err| err.to_string())?;
    zip.write_all(body).map_err(|err| err.to_string())?;
    entries.push(format!("{name} ({} bytes)", body.len()));
    Ok(())
}

fn read_tail(path: &Path, max: u64) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|err| err.to_string())?;
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len > max {
        file.seek(SeekFrom::Start(len - max))
            .map_err(|err| err.to_string())?;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn prune_bundles(dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut bundles: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("diagnostics-") && n.ends_with(".zip"))
        })
        .collect();
    bundles.sort();
    if bundles.len() > keep {
        for old in &bundles[..bundles.len() - keep] {
            let _ = fs::remove_file(old);
        }
    }
}

fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut path = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem}-{n}.{ext}"));
        n += 1;
    }
    path
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `YYYYMMDD-HHMMSS` in UTC.
pub fn timestamp_name() -> String {
    let secs = now_secs();
    let (y, m, d) = crate::system::civil_from_days((secs / 86_400) as i64);
    let rem = secs % 86_400;
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_is_redacted_and_stays_local() {
        let root = std::env::temp_dir().join(format!(
            "msd-diagzip-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let logs = root.join("logs");
        fs::create_dir_all(&logs).unwrap();
        for day in 1..=4 {
            fs::write(
                logs.join(format!("app.2026-12-0{day}.log")),
                format!("day {day} opened C:\\Users\\Ada\\data token=abc\n"),
            )
            .unwrap();
        }
        fs::write(logs.join("crash-5.txt"), "panic text: \"secret words\"").unwrap();
        fs::write(logs.join("crash-5.dmp"), b"MDMP dump bytes").unwrap();
        fs::write(
            logs.join("gpu-incidents.json"),
            r#"[{"cause":"device_lost","gpu_name":"GPU of C:\Users\Ada"}]"#,
        )
        .unwrap();
        let redactor = Redactor::new(Some(r"C:\Users\Ada"), Some("Ada"));
        let input = DiagBundleInput {
            app_version: "0.1.0",
            report: json!({ "question": "What did Ada say?", "transcripts": 3 }),
            logs_dir: &logs,
            max_logs: 3,
            include_crash_dumps: false,
        };
        let bundle = write_diagnostics_zip(&root.join("diagnostics"), &input, &redactor).unwrap();
        assert!(bundle.path.exists());
        assert!(bundle.bytes > 0);
        let names: Vec<&str> = bundle
            .entries
            .iter()
            .map(|e| e.split(' ').next().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "README.txt",
                "report.json",
                "logs/app.2026-12-02.log",
                "logs/app.2026-12-03.log",
                "logs/app.2026-12-04.log",
                "crashes/crash-5.txt",
                "logs/gpu-incidents.json"
            ]
        );
        let mut archive = zip::ZipArchive::new(fs::File::open(&bundle.path).unwrap()).unwrap();
        let mut all = String::new();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).unwrap();
            entry.read_to_string(&mut all).unwrap();
        }
        assert!(all.contains("Nothing was uploaded"));
        assert!(all.contains("\"transcripts\": 3"));
        assert!(!all.contains("Ada"));
        assert!(!all.contains("abc"));
        assert!(!all.contains("secret words"));
        assert!(!all.contains("What did"));
        // Minidumps stay out unless the user ticked the box.
        assert!(!all.contains("MDMP"));
        let with_dumps = DiagBundleInput {
            include_crash_dumps: true,
            ..input
        };
        let bundle =
            write_diagnostics_zip(&root.join("diagnostics"), &with_dumps, &redactor).unwrap();
        assert!(bundle
            .entries
            .iter()
            .any(|e| e.starts_with("crashes/crash-5.dmp")));
        let _ = fs::remove_dir_all(root);
    }
}
