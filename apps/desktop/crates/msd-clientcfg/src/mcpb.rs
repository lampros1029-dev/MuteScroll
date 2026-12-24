//! Claude Desktop bundle: `mutescroll-desktop.mcpb` (manifest 0.3, `server.type "binary"`,
//! entry `server/mutescroll-desktop-mcp.exe`, args `["stdio", "--managed-by=mutescroll-desktop"]`).
//! Opening the file shows Claude's own install screen. The bundled bridge only relays to the
//! app's pipe, so a copy inside a bundle never goes stale.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::{CfgError, BRIDGE_FILE_NAME};

pub const MANIFEST_TEMPLATE: &str = include_str!("../../../mcpb/manifest.json");
const ICON: &[u8] = include_bytes!("../../../assets/icons/128x128@2x.png");
pub const BUNDLE_FILE_NAME: &str = "mutescroll-desktop.mcpb";

/// The manifest with the app version filled in.
pub fn manifest(version: &str) -> Result<Value, CfgError> {
    let mut value: Value =
        serde_json::from_str(MANIFEST_TEMPLATE).map_err(|e| CfgError::Parse(e.to_string()))?;
    value["version"] = Value::String(version.to_string());
    Ok(value)
}

/// Writes the bundle to `out_dir\mutescroll-desktop.mcpb` and returns its path.
pub fn build_bundle(bridge_exe: &Path, out_dir: &Path, version: &str) -> Result<PathBuf, CfgError> {
    let bridge = fs::read(bridge_exe)
        .map_err(|e| CfgError::NotFound(format!("The bridge {} ({e})", bridge_exe.display())))?;
    let manifest =
        serde_json::to_vec_pretty(&manifest(version)?).map_err(|e| CfgError::Io(e.to_string()))?;
    fs::create_dir_all(out_dir).map_err(|e| CfgError::Io(e.to_string()))?;
    let path = out_dir.join(BUNDLE_FILE_NAME);
    let temp = out_dir.join(format!(".{BUNDLE_FILE_NAME}.tmp"));
    let result = (|| {
        let file = fs::File::create(&temp).map_err(|e| CfgError::Io(e.to_string()))?;
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, bytes) in [
            ("manifest.json".to_string(), manifest.as_slice()),
            ("icon.png".to_string(), ICON),
            (format!("server/{BRIDGE_FILE_NAME}"), bridge.as_slice()),
        ] {
            zip.start_file(name, options)
                .map_err(|e| CfgError::Io(e.to_string()))?;
            zip.write_all(bytes)
                .map_err(|e| CfgError::Io(e.to_string()))?;
        }
        let file = zip.finish().map_err(|e| CfgError::Io(e.to_string()))?;
        file.sync_all().map_err(|e| CfgError::Io(e.to_string()))?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    fs::rename(&temp, &path).map_err(|e| CfgError::Io(e.to_string()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn manifest_is_a_binary_server_with_our_marker() {
        let value = manifest("1.2.3").unwrap();
        assert_eq!(value["manifest_version"], "0.3");
        assert_eq!(value["name"], "mutescroll-library");
        assert_eq!(value["display_name"], "MuteScroll Desktop");
        assert_eq!(value["version"], "1.2.3");
        assert_eq!(value["server"]["type"], "binary");
        assert_eq!(
            value["server"]["entry_point"],
            "server/mutescroll-desktop-mcp.exe"
        );
        assert_eq!(
            value["server"]["mcp_config"]["args"],
            serde_json::json!(["stdio", "--managed-by=mutescroll-desktop"])
        );
        let text = MANIFEST_TEMPLATE.to_lowercase();
        for banned in [" any ", "price", "upgrade", "youtube", "tiktok"] {
            assert!(!text.contains(banned), "{banned}");
        }
    }

    #[test]
    fn bundle_contains_manifest_icon_and_bridge() {
        let root = crate::testutil::scratch("mcpb");
        let bridge = root.join(BRIDGE_FILE_NAME);
        fs::write(&bridge, b"MZ fake bridge").unwrap();
        let path = build_bundle(&bridge, &root.join("out"), "0.1.0").unwrap();
        let mut archive = zip::ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
        let mut names: Vec<String> = archive
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "icon.png",
                "manifest.json",
                "server/mutescroll-desktop-mcp.exe"
            ]
        );
        let mut exe = Vec::new();
        archive
            .by_name("server/mutescroll-desktop-mcp.exe")
            .unwrap()
            .read_to_end(&mut exe)
            .unwrap();
        assert_eq!(exe, b"MZ fake bridge");
        let _ = fs::remove_dir_all(root);
    }
}
