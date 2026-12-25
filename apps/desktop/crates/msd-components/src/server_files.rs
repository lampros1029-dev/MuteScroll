//! The answer engine's server files and where the app finds them.
//!
//! The installer ships a trimmed copy of the pinned llama.cpp runtime next to the app, in
//! `<app folder>\<install_dir>` (for example `runtime\llama-b13465`): only `llama-server.exe`
//! and what it loads (`scripts/release/lib.mjs`, `isRuntimeFileKept`), plus licence files and,
//! on clean PCs, the Visual C++ runtime DLLs. The downloader unpacks the whole zip into the
//! components folder instead. Both copies are checked against the same list: the server files
//! with the size and SHA-256 they have inside the pinned zip. Licences and the VC++ DLLs may be
//! there or not; they are never hashed (the DLLs come from Microsoft's redistributable, and a
//! missing one is caught by Repair's `llama-server --version` self-test).
//!
//! The app uses the installed copy first, and the downloaded one when the installed copy is
//! missing or damaged.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::manifest::{Component, Layout};
use crate::verify;

/// One file `llama-server.exe` needs, as it is inside the pinned runtime zip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerFile {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// The runtime build [`SERVER_FILES`] belongs to (`components.toml` runtime `version`).
pub const SERVER_FILES_VERSION: &str = "b13465";

/// The server file set of `llama-b13465-bin-win-vulkan-x64.zip` (SHA-256 `1cdabd06…`), hashed
/// from the verified unpacked zip on 24 Dec 2026. A test re-derives it from the zip when the zip
/// is on the PC. A runtime bump must update this list (a test compares the versions).
#[rustfmt::skip]
pub const SERVER_FILES: &[ServerFile] = &[
    file("llama-server.exe", 10240, "fbc62f33059875454655ea3510e603356fe345657c0f2c3a9c4fecdc4dbe9b24"),
    file("llama-server-impl.dll", 10642944, "b0a4c949cfd17e3e8686e94601936438e9eb505feeea9b441186898307179268"),
    file("llama.dll", 4552192, "d57d2f6a91c1d8f6e1da394270c00a0851115d01289edb6dbb3bb74756447180"),
    file("llama-common.dll", 8948224, "c2ca0acc9c42fa5d660b755a778e4b8b2c4b7a6ede60f1e415f02daffe24f19f"),
    file("mtmd.dll", 3501056, "a29fc169a75035096fe841de2e0a06af9a0da25e1cac5fe03694588527c15609"),
    file("ggml.dll", 78848, "43b0e2ba32fa495ef6b4bc3408b36117edae1c32be61e8baacff695b52efedbd"),
    file("ggml-base.dll", 889856, "2cf48061c8703a55365bbd7c6a4e0fc868ea7b83df9ddc72dee9834f73b910eb"),
    file("ggml-vulkan.dll", 7913984, "0f9d12400ba45c2e0ce66447027f253f09aa1ef50c431fe5c0b7a4a47666282a"),
    file("libomp.dll", 856064, "1e4222f195d84e7355109d778e751dfe3c085e42c947f7fe3d7853181329dd40"),
    file("ggml-cpu-alderlake.dll", 1545216, "cda51238ade0c19d07e1343dda83eab2db6108470925eb964d6ddb87d6d2d3aa"),
    file("ggml-cpu-cannonlake.dll", 1782784, "b7bec92734cb33c761534a3285a9692dbf5f35e9943c3f6ce9c0ca2587f57660"),
    file("ggml-cpu-cascadelake.dll", 1753088, "7a42b26d5d85f2c52dcce5d17eaf77cc7f51a6a68a98499d09e70c180825462e"),
    file("ggml-cpu-cooperlake.dll", 1762304, "45ce2b7d4fbced876c9ca18e3a2f2f6eeb60745e6d991d9b5a8b2b244887795c"),
    file("ggml-cpu-haswell.dll", 1553920, "d715bcb8b78cbc9b0e4ea6bd5d1f575f4ae07f9fdf1f01210a0daeb2535301f1"),
    file("ggml-cpu-icelake.dll", 1761280, "2db3e27706b884c23cfdb1e2b80840ccb3d008d27a8fef9590b586c68f5e8ae9"),
    file("ggml-cpu-ivybridge.dll", 1419264, "591f70af0352e4ff502a10f10cfed21d4a3b73419593c01f29fb0e8150e8167a"),
    file("ggml-cpu-piledriver.dll", 1415168, "f54a016af51308c1407845f3f6d624c7d440ea5fda74c753e85fbd44098ec4f5"),
    file("ggml-cpu-sandybridge.dll", 1391616, "7d7b617c40d8c45168cfce6a00a4d776891f500cbf5bf7d4bed9147a903c73e8"),
    file("ggml-cpu-sapphirerapids.dll", 2039808, "038a0a301096bea0283a90ca16b2b6620d761e66502d863337652e8808609084"),
    file("ggml-cpu-skylakex.dll", 1774592, "ffb81f06e3fd44e992c2d82b3524188b74ba50a2c80dc4220b177089ae64ab27"),
    file("ggml-cpu-sse42.dll", 1013760, "52e3b139aae04a10ec3029416dea348d5f9e644716f85b115f0751dda3fdf3ad"),
    file("ggml-cpu-x64.dll", 1001472, "0b586a0dc539a5ba11d7bfcf9480b9a034ff318cec08f3089198d4c2d6d83c57"),
    file("ggml-cpu-zen4.dll", 1770496, "6afba4bd87870783dcb23dc6e57eb74cc96e6c1951344fd748a1d5e16b52ea5c"),
];

const fn file(name: &'static str, size: u64, sha256: &'static str) -> ServerFile {
    ServerFile { name, size, sha256 }
}

/// Same rule as `isRuntimeFileKept` in `scripts/release/lib.mjs`: the files the installer
/// keeps from the runtime zip (server files, licences, VC++ runtime DLLs).
pub fn is_kept_by_installer(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let Some(stem) = n.strip_suffix(".dll") else {
        return n == "llama-server.exe" || n.starts_with("license") || n.starts_with("licence");
    };
    matches!(
        stem,
        "llama-server-impl"
            | "llama"
            | "llama-common"
            | "mtmd"
            | "ggml"
            | "ggml-base"
            | "ggml-vulkan"
            | "libomp"
            | "msvcp140"
            | "vcruntime140"
            | "vcruntime140_1"
    ) || stem.strip_prefix("ggml-cpu-").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    }) || n.starts_with("license")
        || n.starts_with("licence")
}

/// The pinned server files for this component, or `None` for another build (test manifests,
/// or a runtime bump that has not updated [`SERVER_FILES`]): then only the executable is checked.
pub fn server_files_for(c: &Component) -> Option<&'static [ServerFile]> {
    (c.version == SERVER_FILES_VERSION).then_some(SERVER_FILES)
}

/// Fast check (startup): every server file is there with its pinned size.
pub fn quick_ok(dir: &Path, c: &Component) -> bool {
    let exe_ok = c
        .executable
        .as_deref()
        .is_none_or(|exe| dir.join(exe).is_file());
    exe_ok
        && server_files_for(c).is_none_or(|files| {
            files.iter().all(|f| {
                std::fs::metadata(dir.join(f.name)).is_ok_and(|m| m.is_file() && m.len() == f.size)
            })
        })
}

/// Full check (Verify, Repair): size and SHA-256 of every server file. Returns the names that
/// are missing or differ. `keep_going` is polled between blocks so a cancel stops it.
pub fn verify_dir(
    dir: &Path,
    c: &Component,
    keep_going: &dyn Fn() -> bool,
) -> Result<(), Vec<String>> {
    let mut bad = Vec::new();
    if let Some(exe) = c.executable.as_deref() {
        if !dir.join(exe).is_file() {
            bad.push(exe.to_string());
        }
    }
    for f in server_files_for(c).unwrap_or(&[]) {
        let path = dir.join(f.name);
        let size_ok = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == f.size);
        let hash_ok = size_ok && {
            let mut hasher = Sha256::new();
            verify::hash_file_into(&path, None, &mut hasher, keep_going).is_ok()
                && verify::to_hex(&hasher.finalize()).eq_ignore_ascii_case(f.sha256)
        };
        if !hash_ok && !bad.iter().any(|b| b == f.name) {
            bad.push(f.name.to_string());
        }
    }
    if bad.is_empty() {
        Ok(())
    } else {
        Err(bad)
    }
}

/// The folder of the running app (`current_exe()`'s folder).
pub fn app_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
}

/// Where the installer puts the runtime: `<app_dir>\<install_dir>`.
pub fn installed_dir(c: &Component, app_dir: &Path) -> Option<PathBuf> {
    Layout::new(app_dir).install_dir(c)
}

/// The installer's copy, when its server files are all there (size check).
pub fn installed_ok(c: &Component, app_dir: Option<&Path>) -> Option<PathBuf> {
    let dir = installed_dir(c, app_dir?)?;
    quick_ok(&dir, c).then_some(dir)
}

/// File in the components folder that remembers a damaged installer copy found by Verify.
const DAMAGE_FLAG: &str = ".installed-copy-damaged.json";

fn damage_flag(layout: &Layout) -> PathBuf {
    layout.root.join("runtime").join(DAMAGE_FLAG)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Damage {
    dir: String,
    /// File name and its SHA-256 when Verify found it (empty when it was missing).
    files: Vec<(String, String)>,
}

fn read_damage(layout: &Layout) -> Option<Damage> {
    serde_json::from_str(&std::fs::read_to_string(damage_flag(layout)).ok()?).ok()
}

/// Remember that Verify found these files of the installer copy in `dir` damaged, so the app
/// uses the downloaded copy instead (a damaged file of the same size passes [`quick_ok`]).
pub fn record_damage(layout: &Layout, dir: &Path, bad: &[String]) {
    let files = bad
        .iter()
        .map(|name| {
            let hash = crate::verify::sha256_file(&dir.join(name)).unwrap_or_default();
            (name.clone(), hash)
        })
        .collect();
    let damage = Damage {
        dir: dir.display().to_string(),
        files,
    };
    let path = damage_flag(layout);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&damage) {
        let _ = std::fs::write(path, text);
    }
}

/// Verify found the installer copy whole again.
pub fn clear_damage(layout: &Layout) {
    let _ = std::fs::remove_file(damage_flag(layout));
}

/// At start: forget a damage note once every file it names has changed (for example after a
/// reinstall). Hashes only the named files, and only when a note exists.
pub fn revalidate_damage(c: &Component, layout: &Layout, app_dir: Option<&Path>) {
    let Some(damage) = read_damage(layout) else {
        return;
    };
    let Some(dir) = app_dir.and_then(|d| installed_dir(c, d)) else {
        return;
    };
    if damage.dir != dir.display().to_string() {
        // A note about another folder never applies here (see `installed_usable`).
        return;
    }
    let still_damaged = damage.files.iter().any(|(name, bad_hash)| {
        let now = crate::verify::sha256_file(&dir.join(name)).unwrap_or_default();
        now == *bad_hash
    });
    if !still_damaged {
        clear_damage(layout);
    }
}

/// The installer's copy is there (size check) and Verify has not found it damaged.
pub fn installed_usable(c: &Component, layout: &Layout, app_dir: Option<&Path>) -> bool {
    match installed_ok(c, app_dir) {
        Some(dir) => read_damage(layout).is_none_or(|d| d.dir != dir.display().to_string()),
        None => false,
    }
}

/// The runtime executable to start: the installer's copy next to the app when its files check
/// out, else the downloaded copy in the components folder when it is installed and whole.
pub fn runtime_executable_in(
    c: &Component,
    layout: &Layout,
    app_dir: Option<&Path>,
) -> Option<PathBuf> {
    let exe = c.executable.as_deref()?;
    if installed_usable(c, layout, app_dir) {
        return installed_ok(c, app_dir).map(|dir| dir.join(exe));
    }
    let dir = layout.install_dir(c)?;
    (crate::manager::quick_ready(c, layout) && quick_ok(&dir, c)).then(|| dir.join(exe))
}

/// [`runtime_executable_in`] for the running app's folder.
pub fn runtime_executable(c: &Component, layout: &Layout) -> Option<PathBuf> {
    runtime_executable_in(c, layout, app_dir().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{Manifest, RUNTIME_ID};
    use std::fs;

    fn scratch(name: &str) -> PathBuf {
        let dir = crate::scratch_dir().join(format!("server-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn runtime() -> Component {
        Manifest::compiled().get(RUNTIME_ID).unwrap().clone()
    }

    /// A small stand-in build: the same rules, with files this test can write.
    fn tiny(version: &str) -> Component {
        let mut c = runtime();
        c.version = version.into();
        c.install_dir = Some(format!("runtime/llama-{version}"));
        c
    }

    #[test]
    fn the_list_matches_the_compiled_manifest_and_the_installer_rule() {
        let c = runtime();
        assert_eq!(
            c.version, SERVER_FILES_VERSION,
            "a runtime bump must update SERVER_FILES"
        );
        assert_eq!(c.install_dir.as_deref(), Some("runtime/llama-b13465"));
        assert!(SERVER_FILES.iter().any(|f| f.name == "llama-server.exe"));
        assert_eq!(SERVER_FILES.len(), 23);
        for f in SERVER_FILES {
            assert!(is_kept_by_installer(f.name), "{}", f.name);
            assert_eq!(f.sha256.len(), 64);
        }
        for kept in [
            "LICENSE-LLVM-OpenMP",
            "LICENSE-llama.cpp",
            "msvcp140.dll",
            "vcruntime140_1.dll",
            "ggml-cpu-zen4.dll",
        ] {
            assert!(is_kept_by_installer(kept), "{kept}");
        }
        for dropped in [
            "llama-cli.exe",
            "llama-bench-impl.dll",
            "ggml-rpc.dll",
            "ggml-rpc-server.exe",
            "llama.exe",
            "llama-tokenize.exe",
        ] {
            assert!(!is_kept_by_installer(dropped), "{dropped}");
        }
    }

    /// The pinned zip on this PC (the dev data root, or `MSD_DATA_ROOT`), when it is there.
    fn pinned_zip() -> Option<PathBuf> {
        let c = runtime();
        let root = std::env::var_os("MSD_DATA_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"D:\msd-dev-data"));
        let zip = root.join("components").join("downloads").join(&c.file);
        zip.is_file().then_some(zip)
    }

    #[test]
    fn the_list_is_exactly_the_server_files_inside_the_pinned_zip() {
        let Some(zip_path) = pinned_zip() else {
            eprintln!("skipped: the pinned runtime zip is not on this PC");
            return;
        };
        let c = runtime();
        assert!(
            verify::file_matches(&zip_path, &c.sha256).unwrap(),
            "the zip is the pinned one"
        );
        let mut zip = zip::ZipArchive::new(fs::File::open(&zip_path).unwrap()).unwrap();
        let mut found = Vec::new();
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).unwrap();
            let name = entry
                .name()
                .map(|n| n.rsplit('/').next().unwrap_or("").to_string())
                .unwrap_or_default();
            if entry.is_dir()
                || !is_kept_by_installer(&name)
                || name.to_ascii_lowercase().starts_with("licen")
            {
                continue;
            }
            let mut hasher = Sha256::new();
            let size = std::io::copy(&mut entry, &mut hasher).unwrap();
            found.push((name, size, verify::to_hex(&hasher.finalize())));
        }
        found.sort();
        let mut pinned: Vec<(String, u64, String)> = SERVER_FILES
            .iter()
            .map(|f| (f.name.to_string(), f.size, f.sha256.to_string()))
            .collect();
        pinned.sort();
        assert_eq!(found, pinned);
    }

    #[test]
    fn the_installed_copy_comes_first_and_a_damaged_one_is_skipped() {
        let dir = scratch("order");
        let c = tiny("t9");
        let app = dir.join("app");
        let components = Layout::new(dir.join("components"));
        // Neither copy: nothing to start.
        assert_eq!(runtime_executable_in(&c, &components, Some(&app)), None);

        // Only the installer's copy.
        let installed = installed_dir(&c, &app).unwrap();
        fs::create_dir_all(&installed).unwrap();
        fs::write(installed.join("llama-server.exe"), b"MZ").unwrap();
        assert_eq!(
            runtime_executable_in(&c, &components, Some(&app)),
            Some(installed.join("llama-server.exe"))
        );
        assert!(installed.ends_with(Path::new("app").join("runtime").join("llama-t9")));
        // No app folder known: only the components folder counts.
        assert_eq!(runtime_executable_in(&c, &components, None), None);

        // A downloaded copy too: the installed one still comes first; without it, the
        // downloaded one is used.
        let downloaded = components.install_dir(&c).unwrap();
        fs::create_dir_all(&downloaded).unwrap();
        fs::write(downloaded.join("llama-server.exe"), b"MZ").unwrap();
        let marker = crate::extract::InstallMarker {
            id: c.id.clone(),
            version: c.version.clone(),
            sha256: c.sha256.clone(),
            files: 1,
        };
        fs::write(
            downloaded.join(crate::extract::MARKER),
            serde_json::to_string(&marker).unwrap(),
        )
        .unwrap();
        assert_eq!(
            runtime_executable_in(&c, &components, Some(&app)),
            Some(installed.join("llama-server.exe"))
        );
        // Verify found the installer copy damaged: the downloaded copy is used until the
        // damaged file changes (a reinstall), which the next start notices.
        record_damage(&components, &installed, &["llama-server.exe".to_string()]);
        assert!(!installed_usable(&c, &components, Some(&app)));
        assert_eq!(
            runtime_executable_in(&c, &components, Some(&app)),
            Some(downloaded.join("llama-server.exe"))
        );
        revalidate_damage(&c, &components, Some(&app));
        assert!(
            !installed_usable(&c, &components, Some(&app)),
            "still the same bytes"
        );
        fs::write(installed.join("llama-server.exe"), b"MZ reinstalled").unwrap();
        revalidate_damage(&c, &components, Some(&app));
        assert!(
            installed_usable(&c, &components, Some(&app)),
            "the note is gone"
        );
        assert_eq!(
            runtime_executable_in(&c, &components, Some(&app)),
            Some(installed.join("llama-server.exe"))
        );

        fs::remove_file(installed.join("llama-server.exe")).unwrap();
        assert_eq!(
            runtime_executable_in(&c, &components, Some(&app)),
            Some(downloaded.join("llama-server.exe"))
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_real_build_checks_every_server_file_by_size_then_by_hash() {
        let Some(zip_path) = pinned_zip() else {
            eprintln!("skipped: the pinned runtime zip is not on this PC");
            return;
        };
        let c = runtime();
        let dir = scratch("real");
        let app = dir.join("app");
        let installed = installed_dir(&c, &app).unwrap();
        fs::create_dir_all(&installed).unwrap();
        // Stage it like prepare-bundle.mjs: the zip's kept files only.
        let mut zip = zip::ZipArchive::new(fs::File::open(&zip_path).unwrap()).unwrap();
        let mut staged = 0;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).unwrap();
            let name = entry
                .name()
                .map(|n| n.rsplit('/').next().unwrap_or("").to_string())
                .unwrap_or_default();
            if entry.is_dir() || !is_kept_by_installer(&name) {
                continue;
            }
            let mut out = fs::File::create(installed.join(&name)).unwrap();
            std::io::copy(&mut entry, &mut out).unwrap();
            staged += 1;
        }
        assert!(staged >= SERVER_FILES.len());
        assert!(quick_ok(&installed, &c));
        assert_eq!(verify_dir(&installed, &c, &|| true), Ok(()));
        let layout = Layout::new(dir.join("components"));
        assert_eq!(
            runtime_executable_in(&c, &layout, Some(&app)),
            Some(installed.join("llama-server.exe"))
        );

        // Same size, one byte changed: the quick check passes, the hash check names the file.
        let victim = installed.join("ggml-vulkan.dll");
        let mut bytes = fs::read(&victim).unwrap();
        bytes[4096] ^= 0x5a;
        fs::write(&victim, &bytes).unwrap();
        assert!(quick_ok(&installed, &c));
        assert_eq!(
            verify_dir(&installed, &c, &|| true),
            Err(vec!["ggml-vulkan.dll".to_string()])
        );
        // A missing backend: the quick check already fails, so the app does not use it.
        fs::remove_file(installed.join("ggml-cpu-haswell.dll")).unwrap();
        assert!(!quick_ok(&installed, &c));
        assert_eq!(runtime_executable_in(&c, &layout, Some(&app)), None);
        fs::remove_dir_all(&dir).ok();
    }
}
