//! Private folder permissions for a components folder moved outside `%LOCALAPPDATA%`.
//!
//! A folder made on another drive inherits that drive's ACL; on a non-system NTFS drive the root
//! usually grants `Authenticated Users: Modify`, so another local account could drop a DLL next
//! to `llama-server.exe`. [`make_private`] sets a protected DACL (this user, SYSTEM and
//! Administrators, full control, inherited by everything inside) and Windows propagates it to
//! the files already there.

use std::path::Path;

/// True when `path` is under this user's `%LOCALAPPDATA%` (already private to the user).
pub fn under_local_app_data(path: &Path) -> bool {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return false;
    };
    let local = Path::new(&local);
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    crate::manager::resolved(path).starts_with(canon(local))
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW,
        ProgressInvokeNever, TreeSetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
        TREE_SEC_INFO_RESET,
    };
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorDacl, GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION,
        OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        PSID, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn wide_path(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// Reads a LocalAlloc'd NUL-terminated UTF-16 string and frees it.
    ///
    /// # Safety
    /// `text` must be a valid NUL-terminated string allocated with LocalAlloc.
    unsafe fn take_wide(text: *mut u16) -> String {
        let mut len = 0usize;
        while *text.add(len) != 0 {
            len += 1;
        }
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text as *mut c_void);
        out
    }

    pub fn current_user_sid() -> io::Result<String> {
        // SAFETY: plain Win32 calls with buffers sized by the API; the token handle and the
        // LocalAlloc'd string are released before returning.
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
            Ok(take_wide(text))
        }
    }

    pub fn make_private(path: &Path) -> Result<(), String> {
        let sid = current_user_sid().map_err(|e| format!("Could not read the user SID: {e}"))?;
        // Protected (no inheritance from the drive), full control for this user, SYSTEM and
        // Administrators, inherited by sub-folders and files.
        let sddl = wide(&format!(
            "D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
        ));
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: valid NUL-terminated SDDL; the descriptor is freed below.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(format!(
                "Could not build the folder permissions: {}",
                io::Error::last_os_error()
            ));
        }
        let mut present = 0;
        let mut defaulted = 0;
        let mut dacl: *mut ACL = null_mut();
        // SAFETY: `descriptor` came from the call above; `dacl` points into it.
        let got = unsafe {
            GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted)
        };
        let result = if got == 0 || present == 0 {
            Err("Could not build the folder permissions.".to_string())
        } else {
            let name = wide_path(path);
            // SAFETY: `name` is NUL-terminated; `dacl` stays valid until LocalFree below.
            // TREE_SEC_INFO_RESET walks the whole tree: plain SetNamedSecurityInfoW skips the
            // propagation when the folder's own DACL is already the same, which left files
            // renamed in from another folder with that folder's inherited permissions.
            let status = unsafe {
                TreeSetNamedSecurityInfoW(
                    name.as_ptr(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    dacl,
                    null_mut(),
                    TREE_SEC_INFO_RESET,
                    None,
                    ProgressInvokeNever,
                    std::ptr::null(),
                )
            };
            if status == 0 {
                Ok(())
            } else {
                Err(format!(
                    "Could not make the folder private: {}",
                    io::Error::from_raw_os_error(status as i32)
                ))
            }
        };
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe { LocalFree(descriptor) };
        result
    }

    /// The volume that holds `path` keeps permissions (NTFS, ReFS; not FAT32 or exFAT).
    pub fn supports_acls(path: &Path) -> bool {
        use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
        const FILE_PERSISTENT_ACLS: u32 = 0x0000_0008;
        let name = wide_path(path);
        let mut root = vec![0u16; 1024];
        // SAFETY: NUL-terminated input; `root` holds 1024 characters.
        if unsafe { GetVolumePathNameW(name.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
            return true;
        }
        let mut flags = 0u32;
        // SAFETY: `root` is NUL-terminated by the call above; unused buffers are null with size 0.
        let ok = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                &mut flags,
                null_mut(),
                0,
            )
        };
        // Unknown: assume permissions, so the checks below still run.
        ok == 0 || flags & FILE_PERSISTENT_ACLS != 0
    }

    pub fn owner_sid(path: &Path) -> Result<String, String> {
        let name = wide_path(path);
        let mut owner: PSID = null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: NUL-terminated name; `owner` points into `descriptor`, freed below.
        let status = unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32).to_string());
        }
        let mut text: *mut u16 = null_mut();
        // SAFETY: `owner` is valid while `descriptor` lives; `text` is freed by take_wide.
        let out = if owner.is_null() || unsafe { ConvertSidToStringSidW(owner, &mut text) } == 0 {
            Err(io::Error::last_os_error().to_string())
        } else {
            // SAFETY: LocalAlloc'd, NUL-terminated.
            Ok(unsafe { take_wide(text) })
        };
        // SAFETY: allocated by GetNamedSecurityInfoW.
        unsafe { LocalFree(descriptor) };
        out
    }

    pub fn dacl_sddl(path: &Path) -> Result<String, String> {
        let name = wide_path(path);
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: NUL-terminated name; out pointers are valid; the descriptor is freed below.
        let status = unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32).to_string());
        }
        let mut text: *mut u16 = null_mut();
        // SAFETY: `descriptor` came from GetNamedSecurityInfoW; `text` is freed by take_wide.
        let ok = unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                null_mut(),
            )
        };
        let out = if ok == 0 {
            Err(io::Error::last_os_error().to_string())
        } else {
            // SAFETY: LocalAlloc'd, NUL-terminated.
            Ok(unsafe { take_wide(text) })
        };
        // SAFETY: allocated by GetNamedSecurityInfoW.
        unsafe { LocalFree(descriptor) };
        out
    }
}

/// Protected DACL on `path` (this user, SYSTEM, Administrators), propagated to what is inside.
#[cfg(windows)]
pub fn make_private(path: &Path) -> Result<(), String> {
    win::make_private(path)
}

#[cfg(not(windows))]
pub fn make_private(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// The folder's DACL as SDDL (tests and diagnostics).
#[cfg(windows)]
pub fn dacl_sddl(path: &Path) -> Result<String, String> {
    win::dacl_sddl(path)
}

#[cfg(windows)]
pub fn current_user_sid() -> Result<String, String> {
    win::current_user_sid().map_err(|e| e.to_string())
}

/// Administrators and SYSTEM: a folder an elevated copy of this user (or Windows) created.
const TRUSTED_OWNERS: &[&str] = &["S-1-5-32-544", "S-1-5-18"];

/// `path` is missing, or owned by this user, Administrators or SYSTEM. Another account that
/// owns a folder keeps the right to change its permissions back, so a private DACL alone would
/// not keep it out (R1-W3-01).
#[cfg(windows)]
pub fn owned_by_this_user(path: &Path) -> bool {
    // A FAT32 or exFAT drive keeps no owner (nor permissions): nothing to check there.
    if !path.exists() || !win::supports_acls(path) {
        return true;
    }
    match (win::owner_sid(path), win::current_user_sid()) {
        (Ok(owner), Ok(me)) => owner == me || TRUSTED_OWNERS.contains(&owner.as_str()),
        _ => false,
    }
}

#[cfg(not(windows))]
pub fn owned_by_this_user(_path: &Path) -> bool {
    true
}

/// The volume that holds `path` keeps file permissions (NTFS, ReFS). FAT32 and exFAT do not:
/// there a folder cannot be made private, and nothing tries to.
#[cfg(windows)]
pub fn supports_acls(path: &Path) -> bool {
    win::supports_acls(path)
}

#[cfg(not(windows))]
pub fn supports_acls(_path: &Path) -> bool {
    true
}

/// The folder already has a protected DACL that names no broad group (Everyone, Users,
/// Authenticated Users), so [`make_private`] has nothing to do.
#[cfg(windows)]
pub fn is_private(path: &Path) -> bool {
    win::dacl_sddl(path).is_ok_and(|sddl| {
        sddl.starts_with("D:P") && [";WD)", ";BU)", ";AU)"].iter().all(|g| !sddl.contains(g))
    })
}

#[cfg(not(windows))]
pub fn is_private(_path: &Path) -> bool {
    true
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_private_folder_keeps_out_every_other_account() {
        let dir = crate::scratch_dir().join(format!("acl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("runtime")).unwrap();
        std::fs::write(dir.join("runtime").join("ggml-base.dll"), b"x").unwrap();
        make_private(&dir).unwrap();
        // A file renamed in later keeps its old permissions until the folder is made private
        // again, even though the folder's own DACL does not change.
        let outside = dir.with_file_name(format!("acl-outside-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("ggml-cpu.dll"), b"y").unwrap();
        std::fs::rename(
            outside.join("ggml-cpu.dll"),
            dir.join("runtime").join("ggml-cpu.dll"),
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&outside);
        make_private(&dir).unwrap();
        let sid = current_user_sid().unwrap();
        // SDDL writes the built-in Administrator (RID 500, the CI runner's account) as LA and the
        // built-in Guest (RID 501) as LG instead of the SID string.
        let alias = match sid.rsplit('-').next() {
            Some("500") => "LA",
            Some("501") => "LG",
            _ => sid.as_str(),
        };
        let me = |t: &str| t == sid || t == alias;
        for path in [
            dir.clone(),
            dir.join("runtime"),
            dir.join("runtime").join("ggml-base.dll"),
            dir.join("runtime").join("ggml-cpu.dll"),
        ] {
            let sddl = dacl_sddl(&path).unwrap();
            assert!(
                sddl.contains(&format!(";{sid})")) || sddl.contains(&format!(";{alias})")),
                "{sddl}"
            );
            // Only this user, SYSTEM and Administrators: no Authenticated Users (AU), Users (BU),
            // Everyone (WD) or other accounts.
            for other in [";AU)", ";BU)", ";WD)"] {
                assert!(!sddl.contains(other), "{}: {sddl}", path.display());
            }
            let trustees: Vec<&str> = sddl
                .split('(')
                .skip(1)
                .filter_map(|ace| ace.trim_end_matches(')').rsplit(';').next())
                .collect();
            assert!(
                trustees.iter().all(|t| me(t) || *t == "SY" || *t == "BA"),
                "{}: {sddl}",
                path.display()
            );
        }
        assert!(
            dacl_sddl(&dir).unwrap().starts_with("D:P"),
            "the folder is protected"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
