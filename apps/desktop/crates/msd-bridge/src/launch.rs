//! Starts `MuteScrollDesktop.exe --headless` detached, without a console window, without our
//! stdio handles, and outside the assistant's job object when the job allows it.

use std::path::Path;
use std::process::{Command, Stdio};

#[cfg(windows)]
pub fn start_headless(exe: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    crate::win::clear_std_inherit();
    let spawn = |flags: u32| {
        let mut command = Command::new(exe);
        command
            .arg("--headless")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags);
        if let Some(dir) = exe.parent() {
            command.current_dir(dir);
        }
        command.spawn()
    };
    let base = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    match spawn(base | CREATE_BREAKAWAY_FROM_JOB) {
        Ok(_) => Ok(()),
        // The assistant's job may forbid breakaway (access denied); start inside it instead.
        Err(_) => spawn(base).map(|_| ()).map_err(|error| error.to_string()),
    }
}

#[cfg(not(windows))]
pub fn start_headless(exe: &Path) -> Result<(), String> {
    Command::new(exe)
        .arg("--headless")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}
