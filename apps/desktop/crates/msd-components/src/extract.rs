//! Unpack a verified runtime archive into its versioned folder.
//!
//! Every entry path is checked (no absolute paths, drive letters or `..`), the archive is
//! unpacked into a sibling temp folder, and the folder is renamed into place only when the
//! expected executable is there. A marker file records which archive hash was installed.

use std::fs;
use std::io;
use std::path::{Component as PathPart, Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const MARKER: &str = ".mutescroll-installed.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstallMarker {
    pub id: String,
    pub version: String,
    pub sha256: String,
    pub files: usize,
}

/// A safe relative path for an archive entry, or `None` when it would escape the folder.
pub fn safe_entry_path(name: &str) -> Option<PathBuf> {
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in Path::new(&normalized).components() {
        match part {
            PathPart::Normal(p) => out.push(p),
            PathPart::CurDir => {}
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

pub fn read_marker(install_dir: &Path) -> Option<InstallMarker> {
    let text = fs::read_to_string(install_dir.join(MARKER)).ok()?;
    serde_json::from_str(&text).ok()
}

/// True when `install_dir` holds this exact archive and its executable.
pub fn is_installed(install_dir: &Path, sha256: &str, executable: Option<&str>) -> bool {
    let marker_ok = read_marker(install_dir).is_some_and(|m| m.sha256.eq_ignore_ascii_case(sha256));
    let exe_ok = executable.is_none_or(|exe| install_dir.join(exe).is_file());
    marker_ok && exe_ok
}

/// Unpack `archive` into `install_dir`. If the zip has one top folder that holds everything,
/// that folder is flattened so the executable sits directly in `install_dir`.
pub fn install_zip(
    archive: &Path,
    install_dir: &Path,
    marker: &InstallMarker,
    executable: Option<&str>,
) -> io::Result<()> {
    let parent = install_dir
        .parent()
        .ok_or_else(|| io::Error::other("install folder has no parent"))?;
    fs::create_dir_all(parent)?;
    let staging = parent.join(format!(
        ".{}.staging",
        install_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("install")
    ));
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    fs::create_dir_all(&staging)?;

    let file = fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file).map_err(io::Error::other)?;
    let names: Vec<String> = (0..zip.len())
        .filter_map(|i| {
            zip.by_index(i)
                .ok()
                .map(|e| name_of(e.name(), e.name_raw()))
        })
        .collect();
    let strip = common_top_folder(&names);
    let mut files = 0usize;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(io::Error::other)?;
        let name = name_of(entry.name(), entry.name_raw());
        let Some(rel) = safe_entry_path(&name) else {
            fs::remove_dir_all(&staging).ok();
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("archive entry escapes the folder: {name}"),
            ));
        };
        let rel = match &strip {
            Some(top) => match rel.strip_prefix(top) {
                Ok(inner) if !inner.as_os_str().is_empty() => inner.to_path_buf(),
                _ => continue,
            },
            None => rel,
        };
        let out = staging.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(dir) = out.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut dst = fs::File::create(&out)?;
        io::copy(&mut entry, &mut dst)?;
        files += 1;
    }
    if let Some(exe) = executable {
        if !staging.join(exe).is_file() {
            fs::remove_dir_all(&staging).ok();
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{exe} is missing from the archive"),
            ));
        }
    }
    let marker = InstallMarker {
        files,
        ..marker.clone()
    };
    fs::write(
        staging.join(MARKER),
        serde_json::to_string_pretty(&marker).map_err(io::Error::other)?,
    )?;
    if install_dir.exists() {
        fs::remove_dir_all(install_dir)?;
    }
    crate::download::rename_with_retry(&staging, install_dir)
}

fn name_of(name: zip::result::ZipResult<std::borrow::Cow<'_, str>>, raw: &[u8]) -> String {
    match name {
        Ok(name) => name.into_owned(),
        Err(_) => String::from_utf8_lossy(raw).into_owned(),
    }
}

fn common_top_folder(names: &[String]) -> Option<PathBuf> {
    let mut top: Option<String> = None;
    for name in names {
        let normalized = name.replace('\\', "/");
        let (first, rest) = normalized.split_once('/')?;
        if rest.is_empty() && !normalized.ends_with('/') {
            return None;
        }
        match &top {
            None => top = Some(first.to_string()),
            Some(t) if t == first => {}
            Some(_) => return None,
        }
    }
    top.map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn scratch(name: &str) -> PathBuf {
        let dir = crate::scratch_dir().join(format!("extract-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    fn marker() -> InstallMarker {
        InstallMarker {
            id: "runtime".into(),
            version: "b1".into(),
            sha256: "ab".repeat(32),
            files: 0,
        }
    }

    #[test]
    fn unpacks_and_marks_the_install() {
        let dir = scratch("ok");
        let archive = dir.join("rt.zip");
        make_zip(
            &archive,
            &[
                ("llama-server.exe", b"MZ fake"),
                ("ggml-vulkan.dll", b"dll"),
            ],
        );
        let install = dir.join("runtime").join("llama-b1");
        install_zip(&archive, &install, &marker(), Some("llama-server.exe")).unwrap();
        assert!(install.join("llama-server.exe").is_file());
        assert!(is_installed(
            &install,
            &"AB".repeat(32),
            Some("llama-server.exe")
        ));
        assert_eq!(read_marker(&install).unwrap().files, 2);
        assert!(!is_installed(&install, &"cd".repeat(32), None));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn flattens_a_single_top_folder() {
        let dir = scratch("flat");
        let archive = dir.join("rt.zip");
        make_zip(
            &archive,
            &[
                ("build/bin/llama-server.exe", b"MZ"),
                ("build/bin/llama.dll", b"x"),
            ],
        );
        let install = dir.join("out");
        install_zip(&archive, &install, &marker(), Some("bin/llama-server.exe")).unwrap();
        assert!(install.join("bin").join("llama-server.exe").is_file());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn refuses_zip_slip_and_missing_exe() {
        assert!(safe_entry_path("../evil.dll").is_none());
        assert!(safe_entry_path("C:/Windows/evil.dll").is_none());
        assert!(safe_entry_path("/abs").is_none());
        assert!(safe_entry_path("a\\..\\..\\b").is_none());
        assert_eq!(
            safe_entry_path("./a/b.dll"),
            Some(PathBuf::from("a").join("b.dll"))
        );

        let dir = scratch("slip");
        let archive = dir.join("bad.zip");
        make_zip(&archive, &[("ok.txt", b"1"), ("../../evil.txt", b"2")]);
        let install = dir.join("out");
        assert!(install_zip(&archive, &install, &marker(), None).is_err());
        assert!(!dir.join("evil.txt").exists());
        assert!(!install.exists());

        let archive = dir.join("noexe.zip");
        make_zip(&archive, &[("readme.txt", b"1")]);
        let err = install_zip(&archive, &install, &marker(), Some("llama-server.exe")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        fs::remove_dir_all(&dir).ok();
    }
}
