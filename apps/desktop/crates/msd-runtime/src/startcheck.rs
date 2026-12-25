//! Start check (plan 7.7): before the runtime's servers start, read the import tables of
//! `llama-server.exe` and the ggml DLLs next to it (no spawn) and run `llama-server --version`
//! (it must exit 0 within 5 s). This catches a missing Visual C++ runtime on a clean PC, a
//! server file removed by antivirus, Smart App Control or antivirus blocks and access denied, so
//! the app can say what to do instead of failing on every question.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use msd_components::pe::{self, DllCheck};

/// Plan 7.7: `--version` exits 0 within 5 s.
pub const VERSION_LIMIT: Duration = Duration::from_secs(5);

/// What `llama-server --version` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionRun {
    /// Exit 0; the first line it printed.
    Ok(String),
    /// Windows refused to start it (`raw_os_error`): Smart App Control, Windows Defender
    /// Application Control, antivirus or access denied.
    SpawnRefused(i32),
    /// The file is not there (removed, quarantined).
    NotFound,
    /// It ran and exited with this code.
    Exited(i32),
    /// No exit within the limit (a busy PC); not counted as a failure.
    TimedOut,
}

/// The start check's verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartCheck {
    /// Ready to start (`detail`: the version line, or why the check could not finish).
    Ok(String),
    /// The Microsoft Visual C++ runtime DLLs are missing (names).
    MissingVcRuntime(Vec<String>),
    /// Another DLL is missing or does not fit (0xC0000135 / 0xC0000139, or a server DLL gone).
    MissingDll(String),
    /// Windows security, antivirus or Smart App Control blocked it.
    Blocked(String),
    /// The runtime file is not there.
    NotInstalled,
    /// `--version` exited with another code.
    Failed(i32),
}

impl StartCheck {
    pub fn is_ok(&self) -> bool {
        matches!(self, StartCheck::Ok(_))
    }
}

// NTSTATUS exit codes of a process the loader could not start.
pub const STATUS_DLL_NOT_FOUND: u32 = 0xC000_0135;
pub const STATUS_ENTRYPOINT_NOT_FOUND: u32 = 0xC000_0139;
pub const STATUS_ACCESS_DENIED: u32 = 0xC000_0022;
/// Code integrity refused an image (Smart App Control, WDAC).
pub const STATUS_INVALID_IMAGE_HASH: u32 = 0xC000_0428;
pub const STATUS_ACCESS_DISABLED_BY_POLICY_DEFAULT: u32 = 0xC000_0361;
pub const STATUS_DLL_INIT_FAILED: u32 = 0xC000_0142;

/// Windows errors from `CreateProcess` that mean "blocked": access denied (5), virus infected
/// (225), virus deleted (226), access disabled by policy (1260; Smart App Control and WDAC),
/// and the code-integrity refusals 4551 (ERROR_SYSTEM_INTEGRITY_POLICY_VIOLATION) and 577
/// (ERROR_INVALID_IMAGE_HASH).
pub fn spawn_error_is_block(code: i32) -> bool {
    matches!(code, 5 | 225 | 226 | 577 | 1260 | 4551)
}

/// Run `exe --version` from its own folder, without a window and with critical-error dialogs
/// off (a missing DLL comes back as an exit code). The child is in the runtime's Job Object.
pub fn version_run(exe: &Path, limit: Duration) -> VersionRun {
    if !exe.is_file() {
        return VersionRun::NotFound;
    }
    let mut cmd = Command::new(exe);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::job::creation_flags(false));
    }
    let mut child = match crate::job::quiet_spawn(|| cmd.spawn()) {
        Ok(c) => c,
        Err(e) => {
            return match e.raw_os_error() {
                Some(2) | Some(3) => VersionRun::NotFound,
                Some(code) => VersionRun::SpawnRefused(code),
                None => VersionRun::SpawnRefused(-1),
            }
        }
    };
    let _ = crate::job::adopt(&child);
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut p) = pipe {
                use std::io::Read;
                let _ = p.by_ref().take(64 * 1024).read_to_string(&mut text);
            }
            text
        })
    };
    let out = read(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    );
    let err = read(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    );
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return VersionRun::TimedOut;
            }
        }
    };
    let text = format!(
        "{}\n{}",
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default()
    );
    match status.code() {
        Some(0) => VersionRun::Ok(
            text.lines()
                .map(str::trim)
                .find(|l| l.starts_with("version"))
                .or_else(|| text.lines().map(str::trim).find(|l| !l.is_empty()))
                .unwrap_or("")
                .chars()
                .take(200)
                .collect(),
        ),
        Some(code) => VersionRun::Exited(code),
        None => VersionRun::Exited(-1),
    }
}

/// Combine the import check and the `--version` run. `--version` is the ground truth: when it
/// exits 0 the loader found every DLL (for example a Visual C++ runtime on the PATH), so the
/// import check's findings only go to the log.
pub fn verdict(dlls: &DllCheck, run: &VersionRun) -> StartCheck {
    let missing = || {
        if !dlls.missing_vc_runtime.is_empty() {
            StartCheck::MissingVcRuntime(dlls.missing_vc_runtime.clone())
        } else {
            StartCheck::MissingDll(if dlls.missing_other.is_empty() {
                "a DLL the answer engine needs".to_string()
            } else {
                dlls.missing_other.join(", ")
            })
        }
    };
    match run {
        VersionRun::Ok(version) => StartCheck::Ok(version.clone()),
        VersionRun::NotFound => StartCheck::NotInstalled,
        VersionRun::SpawnRefused(code) if spawn_error_is_block(*code) => {
            StartCheck::Blocked(format!("Windows error {code}"))
        }
        VersionRun::SpawnRefused(code) => StartCheck::Failed(*code),
        VersionRun::Exited(code) => match *code as u32 {
            STATUS_DLL_NOT_FOUND | STATUS_ENTRYPOINT_NOT_FOUND | STATUS_DLL_INIT_FAILED => {
                missing()
            }
            STATUS_ACCESS_DENIED
            | STATUS_INVALID_IMAGE_HASH
            | STATUS_ACCESS_DISABLED_BY_POLICY_DEFAULT => {
                StartCheck::Blocked(format!("exit code 0x{:08X}", *code as u32))
            }
            _ if !dlls.ok() => missing(),
            _ => StartCheck::Failed(*code),
        },
        // A busy PC: the import check decides; with nothing missing the server start goes ahead.
        VersionRun::TimedOut if !dlls.ok() => missing(),
        VersionRun::TimedOut => StartCheck::Ok("no version reply within 5 s".into()),
    }
}

/// The whole start check for the runtime executable `exe`.
pub fn check(exe: &Path, limit: Duration, system_has: &dyn Fn(&str) -> bool) -> StartCheck {
    let Some(dir) = exe.parent() else {
        return StartCheck::NotInstalled;
    };
    let name = exe
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dlls = pe::check_dir(dir, &name, system_has);
    let run = version_run(exe, limit);
    verdict(&dlls, &run)
}

/// [`check`] with the real system folder and the plan's 5 s limit. A pass is remembered for this
/// process (the app's start self-test and the runtime thread both ask; `--version` runs once),
/// as long as the executable's size and modified time stay the same. A failure is never
/// remembered: the next call checks again (the person may have installed the redistributable).
pub fn check_runtime(exe: &Path) -> StartCheck {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    type Key = (std::path::PathBuf, u64, Option<std::time::SystemTime>);
    static PASSED: OnceLock<Mutex<HashMap<Key, StartCheck>>> = OnceLock::new();
    let key = |exe: &Path| -> Option<Key> {
        let meta = std::fs::metadata(exe).ok()?;
        Some((exe.to_path_buf(), meta.len(), meta.modified().ok()))
    };
    let cache = PASSED.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(k) = key(exe) {
        if let Some(hit) = cache.lock().ok().and_then(|c| c.get(&k).cloned()) {
            return hit;
        }
    }
    let verdict = check(exe, VERSION_LIMIT, &pe::in_system_dir);
    if verdict.is_ok() {
        if let (Some(k), Ok(mut c)) = (key(exe), cache.lock()) {
            c.insert(k, verdict.clone());
        }
    }
    verdict
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dlls(vc: &[&str], other: &[&str]) -> DllCheck {
        DllCheck {
            missing_vc_runtime: vc.iter().map(|s| s.to_string()).collect(),
            missing_other: other.iter().map(|s| s.to_string()).collect(),
            ..DllCheck::default()
        }
    }

    #[test]
    fn exit_codes_and_spawn_errors_have_their_verdict() {
        let none = DllCheck::default();
        let vc = dlls(&["msvcp140.dll"], &[]);
        let code = |c: u32| VersionRun::Exited(c as i32);
        assert_eq!(
            verdict(&none, &VersionRun::Ok("version: 1".into())),
            StartCheck::Ok("version: 1".into())
        );
        // The loader found the DLLs elsewhere (PATH): --version decides.
        assert!(verdict(&vc, &VersionRun::Ok("v".into())).is_ok());
        assert_eq!(
            verdict(&vc, &code(STATUS_DLL_NOT_FOUND)),
            StartCheck::MissingVcRuntime(vec!["msvcp140.dll".into()])
        );
        assert!(matches!(
            verdict(&none, &code(STATUS_DLL_NOT_FOUND)),
            StartCheck::MissingDll(_)
        ));
        assert!(matches!(
            verdict(&dlls(&[], &["llama.dll"]), &code(STATUS_ENTRYPOINT_NOT_FOUND)),
            StartCheck::MissingDll(d) if d == "llama.dll"
        ));
        for blocked in [
            STATUS_ACCESS_DENIED,
            STATUS_INVALID_IMAGE_HASH,
            STATUS_ACCESS_DISABLED_BY_POLICY_DEFAULT,
        ] {
            assert!(matches!(
                verdict(&none, &code(blocked)),
                StartCheck::Blocked(_)
            ));
        }
        for refused in [5, 225, 226, 577, 1260, 4551] {
            assert!(matches!(
                verdict(&none, &VersionRun::SpawnRefused(refused)),
                StartCheck::Blocked(_)
            ));
        }
        assert_eq!(
            verdict(&none, &VersionRun::SpawnRefused(87)),
            StartCheck::Failed(87)
        );
        assert_eq!(
            verdict(&none, &VersionRun::NotFound),
            StartCheck::NotInstalled
        );
        assert_eq!(verdict(&none, &code(1)), StartCheck::Failed(1));
        assert!(matches!(
            verdict(&vc, &code(1)),
            StartCheck::MissingVcRuntime(_)
        ));
        // A slow PC is not a failure unless something is missing.
        assert!(verdict(&none, &VersionRun::TimedOut).is_ok());
        assert!(matches!(
            verdict(&vc, &VersionRun::TimedOut),
            StartCheck::MissingVcRuntime(_)
        ));
    }

    #[test]
    fn the_real_runtime_passes_on_this_pc() {
        let real = std::path::PathBuf::from(r"D:\msd-dev-data\components\runtime\llama-b13465")
            .join("llama-server.exe");
        if !real.is_file() {
            eprintln!("skipped: the pinned runtime is not on this PC");
            return;
        }
        let started = Instant::now();
        // The limit is generous here: other builds may keep the PC busy.
        let run = version_run(&real, Duration::from_secs(60));
        eprintln!("--version: {run:?} in {:?}", started.elapsed());
        assert!(
            matches!(run, VersionRun::Ok(ref v) if v.contains("version")),
            "{run:?}"
        );
        let started = Instant::now();
        let verdict = check(&real, Duration::from_secs(60), &pe::in_system_dir);
        eprintln!("start check: {verdict:?} in {:?}", started.elapsed());
        assert!(verdict.is_ok());
        // The app's self-test and the runtime thread share one pass.
        let first = check_runtime(&real);
        let started = Instant::now();
        assert_eq!(check_runtime(&real), first);
        if first.is_ok() {
            assert!(started.elapsed() < Duration::from_millis(100), "cached");
        }
    }
}
