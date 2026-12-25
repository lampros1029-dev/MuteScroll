//! PE import tables, read straight from the files (no spawn): which DLLs `llama-server.exe` and
//! the ggml DLLs next to it load, and whether each one is next to them or in the system folder.
//!
//! The official llama.cpp zip has no Visual C++ runtime DLLs (`MSVCP140.dll`,
//! `VCRUNTIME140.dll`, `VCRUNTIME140_1.dll`): on a PC without Microsoft's redistributable the
//! server cannot start. The installer ships them next to its runtime copy; a downloaded copy gets
//! them from there ([`crate::manager::copy_vc_runtime`]). This check names what is still missing
//! before the runtime is started, so the app can say what to do.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Imports of one PE file (lower-case DLL names).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeImports {
    /// Loaded with the file (the import directory).
    pub imports: Vec<String>,
    /// Loaded on first use (the delay-load directory); not needed to start.
    pub delay: Vec<String>,
}

/// Largest header block read (DOS + NT headers + section table).
const MAX_HEADERS: usize = 64 * 1024;
/// Most import descriptors read from one file.
const MAX_DESCRIPTORS: usize = 4096;

fn bad(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("not a valid PE file: {what}"),
    )
}

fn u16_at(b: &[u8], at: usize) -> io::Result<u16> {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| bad("header too short"))
}

fn u32_at(b: &[u8], at: usize) -> io::Result<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| bad("header too short"))
}

#[derive(Debug, Clone, Copy)]
struct Section {
    va: u32,
    size: u32,
    raw_ptr: u32,
    raw_size: u32,
}

struct Pe {
    file: File,
    sections: Vec<Section>,
    len: u64,
}

impl Pe {
    /// File offset of `rva`, inside a section's raw data.
    fn offset(&self, rva: u32) -> io::Result<u64> {
        for s in &self.sections {
            let span = s.size.max(s.raw_size);
            if rva >= s.va && rva - s.va < span {
                let delta = rva - s.va;
                if delta >= s.raw_size {
                    return Err(bad("address outside the file data"));
                }
                let at = u64::from(s.raw_ptr) + u64::from(delta);
                if at >= self.len {
                    return Err(bad("address past the end of the file"));
                }
                return Ok(at);
            }
        }
        Err(bad("address in no section"))
    }

    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.file.seek(SeekFrom::Start(at))?;
        let mut done = 0;
        while done < buf.len() {
            let n = self.file.read(&mut buf[done..])?;
            if n == 0 {
                break;
            }
            done += n;
        }
        Ok(done)
    }

    /// NUL-terminated ASCII name at `rva` (DLL names are short).
    fn name_at(&mut self, rva: u32) -> io::Result<String> {
        let at = self.offset(rva)?;
        let mut buf = [0u8; 260];
        let n = self.read_at(at, &mut buf)?;
        let end = buf[..n]
            .iter()
            .position(|b| *b == 0)
            .ok_or_else(|| bad("name without an end"))?;
        let name = &buf[..end];
        if name.is_empty() || !name.iter().all(|b| b.is_ascii_graphic()) {
            return Err(bad("name is not plain text"));
        }
        Ok(String::from_utf8_lossy(name).to_ascii_lowercase())
    }

    /// Names from a descriptor table: `size` bytes per entry, the name RVA at `name_field`.
    fn names(
        &mut self,
        rva: u32,
        entry: usize,
        name_field: usize,
        dir_size: u32,
    ) -> io::Result<Vec<String>> {
        if rva == 0 {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let start = self.offset(rva)?;
        // The directory size is a hint; the table ends with an all-zero entry.
        let limit = (dir_size as usize / entry).clamp(1, MAX_DESCRIPTORS) + 1;
        let mut buf = vec![0u8; entry];
        for i in 0..limit.min(MAX_DESCRIPTORS) {
            let n = self.read_at(start + (i * entry) as u64, &mut buf)?;
            if n < entry || buf.iter().all(|b| *b == 0) {
                break;
            }
            let name_rva = u32_at(&buf, name_field)?;
            if name_rva == 0 {
                break;
            }
            let name = self.name_at(name_rva)?;
            if !out.contains(&name) {
                out.push(name);
            }
        }
        Ok(out)
    }
}

/// Read the import and delay-load DLL names of a PE file (32- or 64-bit).
pub fn read_imports(path: &Path) -> io::Result<PeImports> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut head = vec![0u8; MAX_HEADERS.min(len as usize)];
    file.read_exact(&mut head)?;
    if head.get(..2) != Some(b"MZ") {
        return Err(bad("no MZ header"));
    }
    let nt = u32_at(&head, 0x3c)? as usize;
    if head.get(nt..nt + 4) != Some(b"PE\0\0") {
        return Err(bad("no PE signature"));
    }
    let coff = nt + 4;
    let sections_n = u16_at(&head, coff + 2)? as usize;
    let opt_size = u16_at(&head, coff + 16)? as usize;
    let opt = coff + 20;
    let magic = u16_at(&head, opt)?;
    let (count_at, dirs_at) = match magic {
        0x10b => (opt + 92, opt + 96),
        0x20b => (opt + 108, opt + 112),
        _ => return Err(bad("unknown optional header")),
    };
    let dirs = u32_at(&head, count_at)? as usize;
    let dir = |index: usize| -> io::Result<(u32, u32)> {
        if index >= dirs {
            return Ok((0, 0));
        }
        let at = dirs_at + index * 8;
        Ok((u32_at(&head, at)?, u32_at(&head, at + 4)?))
    };
    let (import_rva, import_size) = dir(1)?;
    let (delay_rva, delay_size) = dir(13)?;
    let table = opt + opt_size;
    let mut sections = Vec::with_capacity(sections_n);
    for i in 0..sections_n.min(96) {
        let s = table + i * 40;
        sections.push(Section {
            size: u32_at(&head, s + 8)?,
            va: u32_at(&head, s + 12)?,
            raw_size: u32_at(&head, s + 16)?,
            raw_ptr: u32_at(&head, s + 20)?,
        });
    }
    let mut pe = Pe {
        file,
        sections,
        len,
    };
    Ok(PeImports {
        // IMAGE_IMPORT_DESCRIPTOR: 20 bytes, Name at 12.
        imports: pe.names(import_rva, 20, 12, import_size)?,
        // IMAGE_DELAYLOAD_DESCRIPTOR: 32 bytes, DllNameRVA at 4.
        delay: pe.names(delay_rva, 32, 4, delay_size).unwrap_or_default(),
    })
}

/// API set names (`api-ms-win-*`, `ext-ms-*`): Windows maps them, there is no file to find.
pub fn is_api_set(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("api-ms-") || n.starts_with("ext-ms-")
}

/// The Microsoft Visual C++ runtime DLLs (the x64 redistributable installs them in System32).
pub fn is_vc_runtime(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let Some(stem) = n.strip_suffix(".dll") else {
        return false;
    };
    stem.starts_with("msvcp140")
        || stem.starts_with("vcruntime140")
        || matches!(stem, "concrt140" | "vcomp140" | "vccorlib140")
}

/// DLLs only a GPU backend needs (`vulkan-1.dll` comes with a graphics driver). Without one the
/// GPU backend does not load and answers run on the processor.
pub fn is_gpu_driver_dll(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "vulkan-1.dll" | "nvcuda.dll" | "opencl.dll"
    )
}

/// `C:\Windows\System32` for this (64-bit) process.
#[cfg(windows)]
pub fn system_dir() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = vec![0u16; 520];
    // SAFETY: `buf` holds `buf.len()` u16s; the call writes at most that many.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])))
}

#[cfg(not(windows))]
pub fn system_dir() -> Option<PathBuf> {
    None
}

/// Whether `name` is in the system folder (the real probe for [`check_dir`]).
pub fn in_system_dir(name: &str) -> bool {
    system_dir().is_some_and(|dir| dir.join(name).is_file())
}

/// What the import check found in a runtime folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DllCheck {
    /// Visual C++ runtime DLLs that are neither next to the runtime nor in the system folder.
    pub missing_vc_runtime: Vec<String>,
    /// Other DLLs the server itself needs and cannot find (a damaged or partial runtime).
    pub missing_other: Vec<String>,
    /// DLLs only an optional backend needs (for example `vulkan-1.dll` without a graphics
    /// driver): that backend does not load, the server still runs.
    pub missing_optional: Vec<String>,
    /// Files whose import table could not be read.
    pub unreadable: Vec<String>,
    /// Who imports each missing DLL (for the log).
    pub importers: BTreeMap<String, Vec<String>>,
}

impl DllCheck {
    /// Nothing the server needs to start is missing.
    pub fn ok(&self) -> bool {
        self.missing_vc_runtime.is_empty() && self.missing_other.is_empty()
    }

    /// One line for the log: what is missing and who needs it.
    pub fn summary(&self) -> String {
        if self.ok() && self.missing_optional.is_empty() {
            return "every imported DLL was found".into();
        }
        self.importers
            .iter()
            .map(|(dll, by)| {
                let mut names = by.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
                if by.len() > 3 {
                    names.push_str(&format!(" and {} more", by.len() - 3));
                }
                format!("{dll} (needed by {names})")
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Backends ggml loads by itself from the runtime folder (they are not in the import graph of
/// `llama-server.exe`): the CPU variants and the GPU backends.
fn is_backend(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("ggml-") && n.ends_with(".dll") && n != "ggml-base.dll"
}

/// Follow the import graph of `exe` in `dir`, plus every ggml backend DLL there, and list each
/// imported DLL that is neither in `dir` nor known to `system_has`. API sets are skipped (Windows
/// maps them) and delay-loaded DLLs are not needed to start.
pub fn check_dir(dir: &Path, exe: &str, system_has: &dyn Fn(&str) -> bool) -> DllCheck {
    let local: BTreeSet<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| e.file_name().to_string_lossy().to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let exe = exe.to_ascii_lowercase();
    let mut check = DllCheck::default();
    // (file, reached from the server itself rather than only from an optional backend)
    let mut queue: VecDeque<(String, bool)> = VecDeque::new();
    let mut seen: BTreeMap<String, bool> = BTreeMap::new();
    queue.push_back((exe.clone(), true));
    for name in local.iter().filter(|n| is_backend(n)) {
        queue.push_back((name.clone(), false));
    }
    let mut missing: BTreeMap<String, bool> = BTreeMap::new();
    while let Some((file, core)) = queue.pop_front() {
        match seen.get(&file) {
            Some(was_core) if *was_core || !core => continue,
            _ => {}
        }
        seen.insert(file.clone(), core);
        let imports = match read_imports(&dir.join(&file)) {
            Ok(i) => i.imports,
            Err(_) => {
                if !check.unreadable.contains(&file) {
                    check.unreadable.push(file.clone());
                }
                continue;
            }
        };
        for dll in imports {
            if is_api_set(&dll) {
                continue;
            }
            if local.contains(&dll) {
                queue.push_back((dll, core));
                continue;
            }
            if system_has(&dll) {
                continue;
            }
            let entry = missing.entry(dll.clone()).or_insert(false);
            *entry |= core;
            let by = check.importers.entry(dll).or_default();
            if !by.contains(&file) {
                by.push(file.clone());
            }
        }
    }
    for (dll, core) in missing {
        if is_vc_runtime(&dll) {
            check.missing_vc_runtime.push(dll);
        } else if core && !is_gpu_driver_dll(&dll) {
            check.missing_other.push(dll);
        } else {
            check.missing_optional.push(dll);
        }
    }
    check
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pinned runtime on this PC, when it is there.
    fn real_runtime() -> Option<PathBuf> {
        let root = std::env::var_os("MSD_DATA_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"D:\msd-dev-data"));
        let dir = root.join("components").join("runtime").join(format!(
            "llama-{}",
            crate::server_files::SERVER_FILES_VERSION
        ));
        dir.join("llama-server.exe").is_file().then_some(dir)
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = crate::scratch_dir().join(format!("pe-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn names_are_classified() {
        assert!(is_api_set("api-ms-win-crt-runtime-l1-1-0.dll"));
        assert!(is_api_set("EXT-MS-win-foo.dll"));
        assert!(!is_api_set("kernel32.dll"));
        for vc in [
            "msvcp140.dll",
            "MSVCP140_1.dll",
            "vcruntime140.dll",
            "VCRUNTIME140_1.dll",
        ] {
            assert!(is_vc_runtime(vc), "{vc}");
        }
        assert!(!is_vc_runtime("ucrtbase.dll"));
        assert!(!is_vc_runtime("msvcp140"));
        assert!(is_gpu_driver_dll("Vulkan-1.dll"));
        assert!(is_backend("ggml-cpu-haswell.dll"));
        assert!(is_backend("ggml-vulkan.dll"));
        assert!(!is_backend("ggml-base.dll"));
        assert!(!is_backend("llama.dll"));
    }

    #[test]
    fn junk_is_refused_without_panicking() {
        let dir = scratch("junk");
        for (name, bytes) in [
            ("empty.dll", Vec::new()),
            ("mz.dll", b"MZ".to_vec()),
            ("text.dll", b"just some text, no header".to_vec()),
            ("lfanew.dll", {
                let mut b = vec![0u8; 128];
                b[0] = b'M';
                b[1] = b'Z';
                b[0x3c..0x40].copy_from_slice(&0xffff_fff0u32.to_le_bytes());
                b
            }),
        ] {
            std::fs::write(dir.join(name), bytes).unwrap();
            assert!(read_imports(&dir.join(name)).is_err(), "{name}");
        }
        let check = check_dir(&dir, "llama-server.exe", &|_| true);
        assert_eq!(check.unreadable, vec!["llama-server.exe".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn this_test_binary_reads_like_a_pe_file() {
        // Any Windows executable has an import table with kernel32 (or its API sets).
        let me = std::env::current_exe().unwrap();
        if cfg!(windows) {
            let imports = read_imports(&me).unwrap();
            assert!(
                imports
                    .imports
                    .iter()
                    .any(|n| n == "kernel32.dll" || is_api_set(n)),
                "{imports:?}"
            );
            assert!(system_dir().is_some_and(|d| d.join("kernel32.dll").is_file()));
            assert!(in_system_dir("kernel32.dll"));
            assert!(!in_system_dir("no-such-library-msd.dll"));
        }
    }

    #[test]
    fn the_real_runtime_needs_the_vc_runtime_and_finds_it_next_to_it_or_in_system32() {
        let Some(real) = real_runtime() else {
            eprintln!("skipped: the pinned runtime is not on this PC");
            return;
        };
        let server = read_imports(&real.join("llama-server.exe")).unwrap();
        assert!(
            server.imports.iter().any(|n| n == "llama-server-impl.dll"),
            "{server:?}"
        );
        let impl_dll = read_imports(&real.join("llama-server-impl.dll")).unwrap();
        for vc in ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"] {
            assert!(
                impl_dll.imports.iter().any(|n| n == vc),
                "{vc}: {impl_dll:?}"
            );
        }
        let vulkan = read_imports(&real.join("ggml-vulkan.dll")).unwrap();
        assert!(
            vulkan.imports.iter().any(|n| n == "vulkan-1.dll"),
            "{vulkan:?}"
        );

        // A clean PC: nothing from the redistributable in the system folder, and no graphics
        // driver. Copy the real server files into a folder of their own (no VC++ DLLs there).
        let dir = scratch("clean");
        for entry in std::fs::read_dir(&real).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if (name.ends_with(".dll") || name.ends_with(".exe")) && !is_vc_runtime(&name) {
                std::fs::copy(entry.path(), dir.join(&name)).unwrap();
            }
        }
        let clean_pc = |n: &str| !is_vc_runtime(n) && !is_gpu_driver_dll(n) && in_system_dir(n);
        let check = check_dir(&dir, "llama-server.exe", &clean_pc);
        eprintln!("clean PC: {check:?}");
        assert_eq!(
            check.missing_vc_runtime,
            vec!["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"]
        );
        assert!(check.missing_other.is_empty(), "{check:?}");
        assert_eq!(check.missing_optional, vec!["vulkan-1.dll"]);
        assert!(check.unreadable.is_empty());
        assert!(!check.ok());
        assert!(check.summary().contains("llama-server-impl.dll"));

        // The installer's DLLs next to the server: nothing the server needs is missing.
        for vc in ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"] {
            std::fs::write(dir.join(vc), b"MZ stand-in").unwrap();
        }
        let check = check_dir(&dir, "llama-server.exe", &clean_pc);
        assert!(check.ok(), "{check:?}");
        // The stand-ins are not PE files, so they show as unreadable, which is not a failure.
        assert_eq!(check.unreadable.len(), 3, "{check:?}");

        // A server file removed by antivirus: the server itself cannot start.
        std::fs::remove_file(dir.join("llama.dll")).unwrap();
        let check = check_dir(&dir, "llama-server.exe", &clean_pc);
        assert_eq!(check.missing_other, vec!["llama.dll"]);
        let _ = std::fs::remove_dir_all(&dir);

        // This PC as it is (the redistributable and a graphics driver installed).
        let here = check_dir(&real, "llama-server.exe", &in_system_dir);
        eprintln!("this PC: {}", here.summary());
        assert!(here.ok(), "{here:?}");
    }
}
