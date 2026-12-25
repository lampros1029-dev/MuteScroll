//! Local minidumps for native crashes (D20 stack, plan 7.7): `logs\crash-<ts>.dmp`, at most
//! [`KEEP_DUMPS`] kept. A top-level exception filter (`SetUnhandledExceptionFilter`) writes a
//! small dump with `MiniDumpWriteDump` (threads, stacks, modules and the exception context; never
//! a full-memory dump), a short `crash-<ts>.txt` with the exception code, and marks this start as
//! failed for the crash-loop counter.
//!
//! Dumps never upload. They go into a diagnostics file only when the user ticks the box that says
//! a crash file may contain text from their transcripts (a stack can hold a few words of text).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::redact::Redactor;

/// Newest dumps kept in the logs folder.
pub const KEEP_DUMPS: usize = 5;

struct DumpTarget {
    logs_dir: PathBuf,
    version: String,
    redactor: Redactor,
}

static TARGET: OnceLock<DumpTarget> = OnceLock::new();
static IN_FILTER: AtomicBool = AtomicBool::new(false);

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `crash-<ts>.dmp` or `crash-<ts>-<n>.dmp` → `(ts, n)`.
fn dump_key(name: &str) -> Option<(u64, u32)> {
    let stem = name.strip_prefix("crash-")?.strip_suffix(".dmp")?;
    let (ts, n) = match stem.split_once('-') {
        Some((ts, n)) => (ts, n.parse().ok()?),
        None => (stem, 0),
    };
    Some((ts.parse().ok()?, n))
}

/// Dump files in `logs_dir`, oldest first.
pub fn dump_files(logs_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(logs_dir) else {
        return Vec::new();
    };
    let mut files: Vec<((u64, u32), PathBuf)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            Some((dump_key(&name)?, entry.path()))
        })
        .collect();
    files.sort();
    files.into_iter().map(|(_, path)| path).collect()
}

/// Delete the oldest dumps so at most `keep` remain.
pub fn prune_dumps(logs_dir: &Path, keep: usize) {
    let dumps = dump_files(logs_dir);
    if dumps.len() > keep {
        for old in &dumps[..dumps.len() - keep] {
            let _ = std::fs::remove_file(old);
        }
    }
}

fn next_dump_path(logs_dir: &Path, ts: u64) -> PathBuf {
    let mut path = logs_dir.join(format!("crash-{ts}.dmp"));
    let mut n = 2;
    while path.exists() {
        path = logs_dir.join(format!("crash-{ts}-{n}.dmp"));
        n += 1;
    }
    path
}

/// Install the exception filter. Returns false when it was already installed in this process
/// or the platform has none.
pub fn install(logs_dir: PathBuf, version: String) -> bool {
    let target = DumpTarget {
        logs_dir,
        version,
        redactor: Redactor::from_env(),
    };
    if TARGET.set(target).is_err() {
        return false;
    }
    platform::install()
}

/// Write a dump of this process now (the filter's own path; tests call it with no exception).
pub fn write_dump_now(logs_dir: &Path) -> Result<PathBuf, String> {
    platform::write_dump(logs_dir, std::ptr::null(), 0)
}

/// The filter body, outside the `unsafe extern` shim so it stays readable.
fn on_crash(write: impl FnOnce(&Path) -> Result<PathBuf, String>, code: u32) {
    let Some(target) = TARGET.get() else {
        return;
    };
    let _ = std::fs::create_dir_all(&target.logs_dir);
    let dump = write(&target.logs_dir);
    let dump_note = match &dump {
        Ok(path) => format!(
            "A small crash file was saved next to this one: {}",
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        ),
        Err(err) => format!("No crash file could be written: {err}"),
    };
    let message = format!("native crash: exception 0x{code:08X}\n{dump_note}");
    let _ = crate::logs::write_crash_text(
        &target.logs_dir,
        &target.version,
        &message,
        &target.redactor,
    );
    crate::safemode::record_crash();
    prune_dumps(&target.logs_dir, KEEP_DUMPS);
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        MiniDumpNormal, MiniDumpWithThreadInfo, MiniDumpWithUnloadedModules, MiniDumpWriteDump,
        SetUnhandledExceptionFilter, EXCEPTION_EXECUTE_HANDLER, EXCEPTION_POINTERS,
        MINIDUMP_EXCEPTION_INFORMATION,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
    };

    /// `EXCEPTION_CONTINUE_SEARCH`: let the next handler (or Windows) deal with a nested crash.
    const CONTINUE_SEARCH: i32 = 0;

    pub fn install() -> bool {
        // SAFETY: `filter` has the signature Windows expects and lives for the whole process.
        unsafe { SetUnhandledExceptionFilter(Some(filter)) };
        true
    }

    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        if IN_FILTER.swap(true, Ordering::SeqCst) {
            return CONTINUE_SEARCH;
        }
        // SAFETY: Windows passes valid exception pointers (or null) to the top-level filter.
        let code = unsafe {
            if info.is_null() || (*info).ExceptionRecord.is_null() {
                0
            } else {
                (*(*info).ExceptionRecord).ExceptionCode as u32
            }
        };
        // SAFETY: reads the calling thread's id.
        let thread = unsafe { GetCurrentThreadId() };
        on_crash(|dir| write_dump(dir, info, thread), code);
        // End the process quietly (no Windows Error Reporting dialog, nothing sent).
        EXCEPTION_EXECUTE_HANDLER
    }

    pub fn write_dump(
        logs_dir: &Path,
        info: *const EXCEPTION_POINTERS,
        thread: u32,
    ) -> Result<PathBuf, String> {
        std::fs::create_dir_all(logs_dir).map_err(|err| err.to_string())?;
        let path = next_dump_path(logs_dir, now_secs());
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `wide` is a NUL-terminated path; the handle is closed below.
        let file = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_WRITE,
                0,
                std::ptr::null(),
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if file == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let exception = MINIDUMP_EXCEPTION_INFORMATION {
            ThreadId: thread,
            ExceptionPointers: info as *mut EXCEPTION_POINTERS,
            // The pointers are in this process's own memory.
            ClientPointers: 0,
        };
        let exception_param = if info.is_null() {
            std::ptr::null()
        } else {
            &exception as *const MINIDUMP_EXCEPTION_INFORMATION
        };
        // A small dump: threads with their stacks, loaded and unloaded modules, the exception.
        let kind = MiniDumpNormal | MiniDumpWithThreadInfo | MiniDumpWithUnloadedModules;
        // SAFETY: the process handle is the pseudo-handle of this process; `file` is open for
        // writing; the optional parameters are null or point at a live struct.
        let ok = unsafe {
            MiniDumpWriteDump(
                GetCurrentProcess(),
                GetCurrentProcessId(),
                file,
                kind,
                exception_param,
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        let error = std::io::Error::last_os_error();
        // SAFETY: `file` was opened above and is closed once.
        unsafe { CloseHandle(file) };
        if ok == 0 {
            let _ = std::fs::remove_file(&path);
            return Err(error.to_string());
        }
        Ok(path)
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub fn install() -> bool {
        false
    }

    pub fn write_dump(
        _logs_dir: &Path,
        _info: *const std::ffi::c_void,
        _thread: u32,
    ) -> Result<PathBuf, String> {
        Err("minidumps are written on Windows only".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("MSD_TEST_SCRATCH")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join(format!(
            "msd-dump-{name}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn dump_names_sort_and_prune_to_five() {
        let dir = scratch("prune");
        std::fs::create_dir_all(&dir).unwrap();
        for name in [
            "crash-100.dmp",
            "crash-100-2.dmp",
            "crash-101.dmp",
            "crash-99.dmp",
            "crash-102.dmp",
            "crash-103.dmp",
            "crash-104.dmp",
            "crash-104.txt",
            "app.log",
        ] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let names = |dir: &Path| -> Vec<String> {
            dump_files(dir)
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(
            names(&dir),
            vec![
                "crash-99.dmp",
                "crash-100.dmp",
                "crash-100-2.dmp",
                "crash-101.dmp",
                "crash-102.dmp",
                "crash-103.dmp",
                "crash-104.dmp"
            ]
        );
        prune_dumps(&dir, KEEP_DUMPS);
        assert_eq!(
            names(&dir),
            vec![
                "crash-100-2.dmp",
                "crash-101.dmp",
                "crash-102.dmp",
                "crash-103.dmp",
                "crash-104.dmp"
            ]
        );
        // Crash text and logs are never pruned as dumps.
        assert!(dir.join("crash-104.txt").exists() && dir.join("app.log").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_dump_of_this_process_is_a_small_minidump() {
        let dir = scratch("now");
        let path = write_dump_now(&dir).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"MDMP", "minidump signature");
        // Small type: no full memory (a test process with a full-memory dump is far larger).
        assert!(bytes.len() < 64 * 1024 * 1024, "{} bytes", bytes.len());
        // A second dump in the same second gets its own name.
        let second = write_dump_now(&dir).unwrap();
        assert_ne!(path, second);
        let _ = std::fs::remove_dir_all(dir);
    }
}
