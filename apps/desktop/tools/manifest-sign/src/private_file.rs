//! New files only, and the secret key private to its owner (R1-W3-09).
//!
//! `keygen` writes `manifest.key` with `CREATE_NEW` (never over a file that appeared after the
//! check) and a protected DACL that grants only the file's owner (`OWNER RIGHTS`): a folder on a
//! non-system drive would otherwise pass on `Users: Read` and `Authenticated Users: Modify`.

use std::io::{self, Write};
use std::path::Path;

/// Write `bytes` to a file that must not exist yet. `private`: only the owner may open it.
pub fn write_new(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    let mut file = open_new(path, private)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(not(windows))]
fn open_new(path: &Path, private: bool) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(if private { 0o600 } else { 0o644 })
        .open(path)
}

#[cfg(windows)]
fn open_new(path: &Path, private: bool) -> io::Result<std::fs::File> {
    if !private {
        return std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path);
    }
    win::create_private(path)
}

/// The file's DACL as SDDL (tests).
#[cfg(windows)]
pub fn dacl_sddl(path: &Path) -> io::Result<String> {
    win::dacl_sddl(path)
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{LocalFree, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW,
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW,
        SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
    };
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL};

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn wide_path(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn create_private(path: &Path) -> io::Result<std::fs::File> {
        // Protected: nothing inherited from the folder; full control for the owner only.
        let sddl = wide("D:P(A;;FA;;;OW)");
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: NUL-terminated SDDL; the descriptor is freed below.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let name = wide_path(path);
        // SAFETY: NUL-terminated name; `attributes` and its descriptor outlive the call.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_WRITE,
                0,
                &attributes,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        let error = io::Error::last_os_error();
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe { LocalFree(descriptor) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(error);
        }
        // SAFETY: a valid, owned file handle from CreateFileW.
        Ok(unsafe { std::fs::File::from_raw_handle(handle as _) })
    }

    pub fn dacl_sddl(path: &Path) -> io::Result<String> {
        let name = wide_path(path);
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: NUL-terminated name; out pointers valid; the descriptor is freed below.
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
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let mut text: *mut u16 = null_mut();
        // SAFETY: `descriptor` came from GetNamedSecurityInfoW.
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
            Err(io::Error::last_os_error())
        } else {
            let mut len = 0usize;
            // SAFETY: a LocalAlloc'd NUL-terminated string, freed right after.
            unsafe {
                while *text.add(len) != 0 {
                    len += 1;
                }
                let value = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
                LocalFree(text as *mut c_void);
                Ok(value)
            }
        };
        // SAFETY: allocated by GetNamedSecurityInfoW.
        unsafe { LocalFree(descriptor) };
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_files_never_overwrite_and_the_secret_key_is_private() {
        let base = std::env::var_os("MSD_TEST_SCRATCH")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("msd-keyfile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let secret = dir.join("manifest.key");
        write_new(&secret, b"secret", true).unwrap();
        assert_eq!(std::fs::read(&secret).unwrap(), b"secret");
        let again = write_new(&secret, b"other", true).unwrap_err();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            std::fs::read(&secret).unwrap(),
            b"secret",
            "never overwritten"
        );
        let public = dir.join("manifest.pub");
        write_new(&public, b"public", false).unwrap();
        assert_eq!(
            write_new(&public, b"x", false).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        #[cfg(windows)]
        {
            let sddl = dacl_sddl(&secret).unwrap();
            assert_eq!(sddl, "D:P(A;;FA;;;OW)", "owner only, nothing inherited");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
