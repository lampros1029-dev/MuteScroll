//! Every llama-server child lives in one Windows Job Object with KILL_ON_JOB_CLOSE and
//! DIE_ON_UNHANDLED_EXCEPTION, so a crash or a Task Manager kill of the app can never leave a
//! runtime process behind, and children never show Windows Error Reporting dialogs.

use std::process::Child;

#[cfg(windows)]
mod imp {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    pub struct Job(HANDLE);

    // SAFETY: a job handle is a kernel handle usable from any thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn new() -> std::io::Result<Self> {
            // SAFETY: anonymous job with default security.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let job = Job(handle);
            // SAFETY: all-zero is a valid JOBOBJECT_EXTENDED_LIMIT_INFORMATION.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
            // SAFETY: valid handle; `info` is the struct named by the info class.
            let ok = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if ok == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(job)
        }

        pub fn assign(&self, child: &Child) -> std::io::Result<()> {
            // SAFETY: both handles are valid for the duration of the call.
            let ok = unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) };
            if ok == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: we own the handle. Closing the last handle kills every process in the job.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// The process-wide job. It is never dropped: Windows closes the handle when the app
    /// exits for any reason, and that kills the children.
    pub fn global() -> Option<&'static Job> {
        static JOB: OnceLock<Option<Job>> = OnceLock::new();
        JOB.get_or_init(|| Job::new().ok()).as_ref()
    }
}

#[cfg(not(windows))]
mod imp {
    use std::process::Child;

    pub struct Job;

    impl Job {
        pub fn new() -> std::io::Result<Self> {
            Ok(Job)
        }
        pub fn assign(&self, _child: &Child) -> std::io::Result<()> {
            Ok(())
        }
    }

    pub fn global() -> Option<&'static Job> {
        static JOB: Job = Job;
        Some(&JOB)
    }
}

pub use imp::{global, Job};

/// Put `child` in the process-wide job. Fails only if Windows refuses (then the caller kills
/// the child rather than risk an orphan).
pub fn adopt(child: &Child) -> std::io::Result<()> {
    match global() {
        Some(job) => job.assign(child),
        None => Err(std::io::Error::other("no job object")),
    }
}

/// Creation flags for runtime children: no console window, and the given priority class.
/// Foreground children name NORMAL_PRIORITY_CLASS explicitly: without a class flag Windows gives
/// a child the class of a parent that runs at Idle or BelowNormal, and answers keep normal
/// priority whatever started the app (seen with a lowered test runner on CI).
#[cfg(windows)]
pub fn creation_flags(background: bool) -> u32 {
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, NORMAL_PRIORITY_CLASS,
    };
    if background {
        CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS
    } else {
        CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS
    }
}

/// Run `spawn` with the process error mode set to fail critical errors and skip the fault box,
/// so the child inherits it: a runtime missing `MSVCP140.dll` (a PC without the Visual C++
/// runtime) exits with an error code instead of Windows showing a "System Error" dialog on
/// every restart attempt. The previous mode is restored afterwards.
#[cfg(windows)]
pub fn quiet_spawn<T>(spawn: impl FnOnce() -> T) -> T {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        GetErrorMode, SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX,
    };
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: plain process-wide flag reads and writes.
    let previous = unsafe { GetErrorMode() };
    unsafe { SetErrorMode(previous | SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
    let out = spawn();
    unsafe { SetErrorMode(previous) };
    out
}

#[cfg(not(windows))]
pub fn quiet_spawn<T>(spawn: impl FnOnce() -> T) -> T {
    spawn()
}

#[cfg(not(windows))]
pub fn creation_flags(_background: bool) -> u32 {
    0
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    fn long_child() -> Child {
        // `ping -n 30` runs about 30 s; it is a console program, started without a window.
        Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(creation_flags(true))
            .spawn()
            .expect("ping starts")
    }

    #[test]
    fn closing_the_job_kills_its_children() {
        let job = Job::new().unwrap();
        let mut child = long_child();
        job.assign(&child).unwrap();
        assert!(child.try_wait().unwrap().is_none());
        drop(job);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "child survived the job");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn global_job_adopts_children() {
        let mut child = long_child();
        adopt(&child).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
