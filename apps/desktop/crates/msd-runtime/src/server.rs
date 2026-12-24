//! One llama-server child process: spawn (no window, inside the Job Object, cwd = the runtime's
//! own folder, so ggml's backend loader never picks up a DLL from the models folder),
//! stderr/stdout captured to `logs\llama-<role>.log` with a line cap and the key redacted,
//! `/health` wait, and kill.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::http;
use crate::job;
use crate::launch::{Device, LaunchPlan, ServerRole};

/// Lines kept in memory for error messages and device-lost detection.
const TAIL_LINES: usize = 60;
/// Lines written to the log file per server start (then the file stops growing).
const LOG_LINE_CAP: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    /// Windows security, antivirus or Smart App Control refused to run the runtime.
    Blocked(String),
    /// A DLL is missing (for example the Visual C++ runtime on a clean PC).
    MissingDll(String),
    /// `llama-server.exe` is not there (not downloaded yet, or removed by antivirus).
    NotInstalled,
    /// The process exited while loading. `gpu_lost` is set when the log shows a lost device.
    Exited {
        code: Option<i32>,
        detail: String,
        gpu_lost: bool,
        port_in_use: bool,
    },
    /// No healthy answer within the time limit.
    Timeout(String),
    Io(String),
    /// The load was stopped on purpose (shutdown, remove, move): not a crash.
    Stopped,
}

impl StartError {
    pub fn user_message(&self) -> String {
        match self {
            // Repair cannot lift a block (it re-downloads the same files), so the next step is
            // the security software's own "allow" or "restore".
            StartError::Blocked(_) => "Windows blocked the answer engine. Allow MuteScroll Desktop in Windows Security or your antivirus (restore it if it was quarantined), then restart the app. Search and assistants keep working.".into(),
            StartError::MissingDll(_) => "The answer engine is missing a Windows component (the Microsoft Visual C++ runtime). Reinstall MuteScroll Desktop, or install the Microsoft Visual C++ Redistributable (x64). Search keeps working.".into(),
            StartError::NotInstalled => "The answer engine is not installed yet. It downloads with the other components.".into(),
            StartError::Exited { .. } => "The answer engine stopped while loading the model.".into(),
            StartError::Timeout(_) => "The answer engine did not start in time.".into(),
            StartError::Io(e) => format!("The answer engine could not start: {e}"),
            StartError::Stopped => STOPPED.into(),
        }
    }

    pub fn gpu_lost(&self) -> bool {
        matches!(self, StartError::Exited { gpu_lost: true, .. })
    }
}

/// Status message after a load was stopped on purpose.
pub const STOPPED: &str = "The answer engine was stopped.";

/// Shared tail of the child's output.
#[derive(Clone, Default)]
pub struct OutputTail(Arc<Mutex<VecDeque<String>>>);

impl OutputTail {
    fn push(&self, line: String) {
        if let Ok(mut q) = self.0.lock() {
            if q.len() >= TAIL_LINES {
                q.pop_front();
            }
            q.push_back(line);
        }
    }

    pub fn lines(&self) -> Vec<String> {
        self.0
            .lock()
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn contains(&self, needle: &str) -> bool {
        let needle = needle.to_ascii_lowercase();
        self.lines()
            .iter()
            .any(|l| l.to_ascii_lowercase().contains(&needle))
    }

    /// The device went away (Vulkan device lost, driver reset).
    pub fn device_lost(&self) -> bool {
        self.contains("device_lost") || self.contains("devicelost") || self.contains("device lost")
    }
}

pub struct ServerProcess {
    child: Child,
    pub role: ServerRole,
    pub device: Device,
    pub port: u16,
    pub api_key: String,
    pub started: Instant,
    pub tail: OutputTail,
    /// Logical batch (`-b`) the server reads the prompt in.
    pub batch: u32,
}

pub struct SpawnSpec<'a> {
    pub exe: &'a Path,
    /// Full path of the model file, passed as an absolute path. The working directory is the
    /// runtime's own folder: ggml loads `ggml-*.dll` backends from the working directory too, and
    /// a models folder on another drive may be writable by other accounts.
    pub model: &'a Path,
    pub logs_dir: &'a Path,
    pub plan: LaunchPlan,
    /// Lower priority for background roles (embed, rerank).
    pub background: bool,
}

/// The `-m` argument: the model's absolute path. llama-server (b13465) reads its command line as
/// UTF-16, so a Greek user name or folder name works (checked with a non-ASCII hard link).
pub fn model_argument(model: &Path) -> Result<String, StartError> {
    let absolute = if model.is_absolute() {
        model.to_path_buf()
    } else {
        std::path::absolute(model).map_err(|e| StartError::Io(e.to_string()))?
    };
    absolute
        .to_str()
        .map(str::to_string)
        .ok_or_else(|| StartError::Io("the model path is not valid text".into()))
}

impl ServerProcess {
    pub fn spawn(spec: SpawnSpec<'_>) -> Result<Self, StartError> {
        if !spec.exe.is_file() {
            return Err(StartError::NotInstalled);
        }
        if !spec.model.is_file() {
            return Err(StartError::Io("the model file is missing".into()));
        }
        let runtime_dir = spec
            .exe
            .parent()
            .ok_or_else(|| StartError::Io("the runtime path has no folder".into()))?;
        let mut plan = spec.plan;
        plan.model_file = model_argument(spec.model)?;
        let mut cmd = Command::new(spec.exe);
        cmd.args(plan.args())
            .current_dir(runtime_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(job::creation_flags(spec.background));
        }
        let mut child = job::quiet_spawn(|| cmd.spawn()).map_err(classify_spawn_error)?;
        if let Err(e) = job::adopt(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(StartError::Io(format!(
                "could not supervise the runtime: {e}"
            )));
        }
        // Background roles also get EcoQoS (plan 4.3); in-app answers keep normal priority.
        #[cfg(windows)]
        if spec.background {
            use std::os::windows::io::AsRawHandle;
            let _ = crate::host::set_eco_qos(child.as_raw_handle(), true);
        }
        let tail = OutputTail::default();
        let log = open_log(spec.logs_dir, plan.role);
        if let Some(log) = &log {
            let mut guard = log.lock().unwrap_or_else(|e| e.into_inner());
            let _ = writeln!(
                guard,
                "---- start {} on {} port {} args {:?}",
                plan.role.key(),
                plan.device.arg(),
                plan.port,
                plan.redacted_args()
            );
        }
        if let Some(out) = child.stdout.take() {
            pump(out, tail.clone(), log.clone(), plan.api_key.clone());
        }
        if let Some(err) = child.stderr.take() {
            pump(err, tail.clone(), log, plan.api_key.clone());
        }
        Ok(Self {
            child,
            role: plan.role,
            device: plan.device.clone(),
            port: plan.port,
            api_key: plan.api_key,
            started: Instant::now(),
            tail,
            batch: plan.batch.unwrap_or(crate::launch::DEFAULT_BATCH),
        })
    }

    /// Wait until `/health` answers 200. 503 means the model is still loading.
    pub fn wait_healthy(&mut self, timeout: Duration) -> Result<(), StartError> {
        self.wait_healthy_until(timeout, &|| false)
    }

    /// Same, ending early (the child is killed) once `stop` returns true.
    pub fn wait_healthy_until(
        &mut self,
        timeout: Duration,
        stop: &dyn Fn() -> bool,
    ) -> Result<(), StartError> {
        let deadline = Instant::now() + timeout;
        loop {
            if stop() {
                self.kill();
                return Err(StartError::Stopped);
            }
            if let Some(status) = self
                .child
                .try_wait()
                .map_err(|e| StartError::Io(e.to_string()))?
            {
                // Give the pump threads a moment to collect the last lines.
                std::thread::sleep(Duration::from_millis(150));
                return Err(self.exit_error(status.code()));
            }
            let req = http::Request::get("/health")
                .key(&self.api_key)
                .timeout(Duration::from_secs(2));
            if let Ok(resp) = http::send(self.port, &req) {
                if resp.status == 200 {
                    return Ok(());
                }
            }
            if Instant::now() >= deadline {
                let detail = self.tail.lines().join("\n");
                self.kill();
                return Err(StartError::Timeout(detail));
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn exit_code(&mut self) -> Option<i32> {
        self.child.try_wait().ok().flatten().and_then(|s| s.code())
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Set the priority class (background servers drop to idle while the person types).
    #[cfg(windows)]
    pub fn set_priority(&self, priority: crate::host::Priority) -> bool {
        use std::os::windows::io::AsRawHandle;
        crate::host::set_priority(self.child.as_raw_handle(), priority)
    }

    #[cfg(not(windows))]
    pub fn set_priority(&self, _priority: crate::host::Priority) -> bool {
        false
    }

    /// The priority class, when Windows says.
    #[cfg(windows)]
    pub fn priority(&self) -> Option<crate::host::Priority> {
        use std::os::windows::io::AsRawHandle;
        crate::host::priority_of(self.child.as_raw_handle())
    }

    #[cfg(not(windows))]
    pub fn priority(&self) -> Option<crate::host::Priority> {
        None
    }

    /// Whether EcoQoS is on for the process.
    #[cfg(windows)]
    pub fn eco_qos(&self) -> Option<bool> {
        use std::os::windows::io::AsRawHandle;
        crate::host::eco_qos_of(self.child.as_raw_handle())
    }

    #[cfg(not(windows))]
    pub fn eco_qos(&self) -> Option<bool> {
        None
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn exit_error(&self, code: Option<i32>) -> StartError {
        let detail = self.tail.lines().join("\n");
        // NTSTATUS values arrive as negative i32 exit codes.
        match code.map(|c| c as u32) {
            Some(0xC000_0135) => StartError::MissingDll(detail),
            Some(0xC000_0022) => StartError::Blocked(detail),
            _ => StartError::Exited {
                code,
                gpu_lost: self.tail.device_lost(),
                port_in_use: self.tail.contains("couldn't bind")
                    || self.tail.contains("address already in use")
                    || self.tail.contains("failed to bind"),
                detail,
            },
        }
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        self.kill();
    }
}

fn classify_spawn_error(e: std::io::Error) -> StartError {
    match e.raw_os_error() {
        // ERROR_ACCESS_DENIED, ERROR_VIRUS_INFECTED, ERROR_VIRUS_DELETED,
        // ERROR_ACCESS_DISABLED_BY_POLICY (Smart App Control and WDAC use this).
        Some(5) | Some(225) | Some(226) | Some(1260) | Some(4551) => {
            StartError::Blocked(e.to_string())
        }
        Some(2) | Some(3) => StartError::NotInstalled,
        _ => StartError::Io(e.to_string()),
    }
}

type SharedLog = Arc<Mutex<File>>;

fn open_log(dir: &Path, role: ServerRole) -> Option<SharedLog> {
    std::fs::create_dir_all(dir).ok()?;
    let path: PathBuf = dir.join(format!("llama-{}.log", role.key()));
    // Start a fresh file once it passes 5 MB, keeping one previous copy.
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 5 * 1024 * 1024) {
        let _ = std::fs::rename(&path, dir.join(format!("llama-{}.old.log", role.key())));
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()?;
    Some(Arc::new(Mutex::new(file)))
}

fn pump<R: Read + Send + 'static>(
    reader: R,
    tail: OutputTail,
    log: Option<SharedLog>,
    key: String,
) {
    std::thread::Builder::new()
        .name("msd-runtime-log".into())
        .spawn(move || {
            let mut written = 0usize;
            let reader = BufReader::new(reader);
            for line in reader.split(b'\n') {
                let Ok(bytes) = line else { break };
                let text = String::from_utf8_lossy(&bytes)
                    .trim_end_matches('\r')
                    .replace(&key, "<key>");
                if let Some(log) = &log {
                    if written < LOG_LINE_CAP {
                        if let Ok(mut f) = log.lock() {
                            let _ = writeln!(f, "{text}");
                        }
                        written += 1;
                    }
                }
                tail.push(text);
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_are_classified() {
        let blocked = classify_spawn_error(std::io::Error::from_raw_os_error(1260));
        assert!(matches!(blocked, StartError::Blocked(_)));
        let missing = classify_spawn_error(std::io::Error::from_raw_os_error(2));
        assert_eq!(missing, StartError::NotInstalled);
        assert!(StartError::MissingDll(String::new())
            .user_message()
            .contains("Visual C++"));
    }

    #[test]
    fn tail_detects_device_loss() {
        let tail = OutputTail::default();
        for i in 0..100 {
            tail.push(format!("line {i}"));
        }
        assert_eq!(tail.lines().len(), TAIL_LINES);
        assert!(!tail.device_lost());
        tail.push("ggml_vulkan: vk::Device::waitForFences: ErrorDeviceLost".into());
        assert!(tail.device_lost());
    }
}
