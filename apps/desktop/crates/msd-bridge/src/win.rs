//! Small Win32 helpers for the bridge (no PowerShell, no extra processes).

use std::ffi::c_void;
use std::io;
use std::path::PathBuf;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{
    CloseHandle, LocalFree, SetHandleInformation, GENERIC_READ, GENERIC_WRITE, HANDLE,
    HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Console::{
    AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_HANDLE,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The named mutex the MuteScroll Desktop installer holds while it runs (`installer/hooks.nsh`).
pub const SETUP_MUTEX: &str = "Local\\MuteScrollDesktopSetup";

/// True while a mutex named `name` exists in this session (the installer is running).
pub fn mutex_exists(name: &str) -> bool {
    use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    let name = wide(name);
    // SAFETY: a NUL-terminated name; the handle, when one is returned, is closed at once.
    unsafe {
        let handle = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr());
        if handle.is_null() {
            return false;
        }
        CloseHandle(handle);
        true
    }
}

/// The MuteScroll Desktop installer is running: the bridge must not start the app meanwhile,
/// or the installer finds its files in use (an upgrade while an assistant holds the bridge).
pub fn setup_running() -> bool {
    mutex_exists(SETUP_MUTEX)
}

/// The current user's SID as a string (`S-1-5-21-…`).
pub fn current_user_sid() -> io::Result<String> {
    // SAFETY: Win32 calls with API-sized buffers; handles and strings are released.
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut needed = 0u32;
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed);
        let mut buffer = vec![0u8; needed.max(64) as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr() as *mut c_void,
            buffer.len() as u32,
            &mut needed,
        );
        let error = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(error);
        }
        let user = &*(buffer.as_ptr() as *const TOKEN_USER);
        let mut text: *mut u16 = null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0usize;
        while *text.add(len) != 0 {
            len += 1;
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text as *mut c_void);
        Ok(sid)
    }
}

/// Image path of the process serving a named pipe the bridge is connected to.
pub fn pipe_server_image(pipe: &impl std::os::windows::io::AsRawHandle) -> io::Result<PathBuf> {
    let pipe = pipe.as_raw_handle() as HANDLE;
    // SAFETY: `pipe` is a live client handle; the process handle is closed before returning.
    unsafe {
        let mut pid = 0u32;
        if GetNamedPipeServerProcessId(pipe, &mut pid) == 0 {
            return Err(io::Error::last_os_error());
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0u16; 32_768];
        let mut size = buffer.len() as u32;
        let ok =
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut size);
        let error = io::Error::last_os_error();
        CloseHandle(process);
        if ok == 0 {
            return Err(error);
        }
        Ok(PathBuf::from(String::from_utf16_lossy(
            &buffer[..size as usize],
        )))
    }
}

/// A `REG_SZ` value under HKCU.
pub fn hkcu_string(subkey: &str, value: &str) -> Option<String> {
    let subkey = wide(subkey);
    let value = wide(value);
    let mut size = 0u32;
    // SAFETY: first call asks for the size, second fills a buffer of that size.
    unsafe {
        if RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut size,
        ) != 0
            || size == 0
        {
            return None;
        }
        let mut buffer = vec![0u16; (size as usize).div_ceil(2) + 1];
        let mut bytes = (buffer.len() * 2) as u32;
        if RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buffer.as_mut_ptr() as *mut c_void,
            &mut bytes,
        ) != 0
        {
            return None;
        }
        let len = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        let text = String::from_utf16_lossy(&buffer[..len]);
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }
}

/// Stops our stdio handles from leaking into a process we start. Otherwise the app would hold
/// the assistant's pipes open and the assistant would never see the bridge exit.
pub fn clear_std_inherit() {
    for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: GetStdHandle returns our own handle or null; clearing a flag is harmless.
        unsafe {
            let handle = GetStdHandle(id);
            if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

fn std_valid(id: STD_HANDLE) -> bool {
    // SAFETY: read-only query of our own std handle.
    let handle = unsafe { GetStdHandle(id) };
    !handle.is_null() && handle != INVALID_HANDLE_VALUE
}

/// GUI-subsystem builds have no console. For `--version`, `--self-test` and
/// `--unregister-assistants` run from a terminal, attach to the parent's console so output
/// shows. When stdout is already redirected (a pipe or file), nothing changes.
pub fn attach_parent_console() {
    if std_valid(STD_OUTPUT_HANDLE) {
        return;
    }
    // SAFETY: AttachConsole fails harmlessly without a parent console.
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return;
        }
        if !std_valid(STD_OUTPUT_HANDLE) {
            let name = wide("CONOUT$");
            let handle = CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null_mut(),
                OPEN_EXISTING,
                0,
                null_mut(),
            );
            if handle != INVALID_HANDLE_VALUE {
                SetStdHandle(STD_OUTPUT_HANDLE, handle);
                SetStdHandle(STD_ERROR_HANDLE, handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setup_mutex_is_seen_only_while_it_exists() {
        use windows_sys::Win32::System::Threading::CreateMutexW;
        let name = format!("Local\\MuteScrollDesktopSetupTest-{}", std::process::id());
        assert!(!mutex_exists(&name));
        let wide_name = wide(&name);
        // SAFETY: a NUL-terminated name; the handle is closed below.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide_name.as_ptr()) };
        assert!(!handle.is_null());
        assert!(mutex_exists(&name));
        // SAFETY: the handle from CreateMutexW above.
        unsafe { CloseHandle(handle) };
        assert!(!mutex_exists(&name));
        assert_eq!(SETUP_MUTEX, "Local\\MuteScrollDesktopSetup");
        // The installer creates the same name (installer/hooks.nsh).
        let hooks = include_str!("../../../installer/hooks.nsh");
        assert_eq!(
            hooks
                .matches(r#"CreateMutexW(p 0, i 0, w "Local\MuteScrollDesktopSetup")"#)
                .count(),
            2,
            "installer and uninstaller hold the setup mutex"
        );
    }
}
