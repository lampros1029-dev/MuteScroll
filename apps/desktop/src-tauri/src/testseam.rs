//! Test seams for the native E2E harness (`tests/e2e-native`), read from the JSON file named by
//! `MSD_TEST_SEAMS`. **Debug builds only**: a release build never reads the variable or the
//! file, so nothing here can change how the shipped app behaves.
//!
//! The file is read again on every use, so a test can change it while the app runs (a
//! connection that turns metered, a laptop that goes on battery). Fields, all optional:
//!
//! - `net_cost`: `"metered"`, `"unmetered"` or `"unknown"` in place of Windows' connection cost.
//! - `on_battery`: `true` or `false` in place of Windows' power source.
//! - `webview2_version`: the WebView2 Runtime version the start self-test sees.
//! - `manifest_pubkey`: a throw-away minisign public key (`RW…`) the signed-manifest check uses
//!   in place of the compiled-in slot, which keeps its placeholder (D16).
//! - `manifest_url`: where `components.json` is read (its `.minisig` sits next to it); with a
//!   test key only, never the product URL.
//! - `registry_key`: a throw-away `Software\MuteScroll\DesktopTest-*` key under HKCU in place
//!   of the app's own key, so Move data can run in a test without writing the real key.

use std::path::PathBuf;

/// The environment variable that names the seam file.
pub const SEAMS_ENV: &str = "MSD_TEST_SEAMS";

/// Seams are honoured in this build (debug builds only).
pub const ENABLED: bool = cfg!(debug_assertions);

fn seam_file() -> Option<PathBuf> {
    if !ENABLED {
        return None;
    }
    std::env::var_os(SEAMS_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The seam file's JSON, or `None` (release build, no variable, unreadable file).
fn seams() -> Option<serde_json::Value> {
    let path = seam_file()?;
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn text(field: &str) -> Option<String> {
    seams()?
        .get(field)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// `net_cost` in place of Windows' connection cost.
pub fn net_cost() -> Option<msd_components::NetCost> {
    match text("net_cost")?.as_str() {
        "metered" => Some(msd_components::NetCost::Metered),
        "unmetered" => Some(msd_components::NetCost::Unmetered),
        "unknown" => Some(msd_components::NetCost::Unknown),
        _ => None,
    }
}

/// `on_battery` as the power probe answers it: `Some(false)` on battery, `Some(true)` on AC.
pub fn on_ac_power() -> Option<Option<bool>> {
    seams()?.get("on_battery")?.as_bool().map(|b| Some(!b))
}

/// `webview2_version` in place of the installed WebView2 Runtime's version.
pub fn webview2_version() -> Option<String> {
    text("webview2_version")
}

/// The only registry keys the seam may name: throw-away test keys, never the app's own.
pub const TEST_KEY_PREFIX: &str = r"Software\MuteScroll\DesktopTest-";

/// The app's key under `HKEY_CURRENT_USER` (`DataRoot`, `ModelsRoot`): `registry_key` from the
/// seam file when it names a `Software\MuteScroll\DesktopTest-*` key, else the real one. A test
/// that moves data uses its own key and deletes it afterwards.
pub fn app_key() -> String {
    text("registry_key")
        .filter(|key| key.starts_with(TEST_KEY_PREFIX) && key.len() > TEST_KEY_PREFIX.len())
        .unwrap_or_else(|| msd_diag::reg::APP_KEY.to_string())
}

/// A throw-away manifest key and the URL of its test `components.json`.
pub fn manifest_key_and_url() -> Option<(String, String)> {
    Some((text("manifest_pubkey")?, text("manifest_url")?))
}

/// Install the seams that replace a probe for the whole process (called once at start).
pub fn install() {
    if seam_file().is_none() {
        return;
    }
    tracing::warn!("debug build: test seams from {SEAMS_ENV} are on");
    msd_runtime::host::set_power_probe(Some(std::sync::Arc::new(|| {
        on_ac_power().unwrap_or_else(msd_components::power::on_ac_power)
    })));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seam_file_is_read_again_on_every_use_and_only_in_debug_builds() {
        assert_eq!(ENABLED, cfg!(debug_assertions));
        let dir = std::env::var_os("MSD_TEST_SCRATCH")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("msd-seams-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("seams.json");
        std::fs::write(
            &file,
            r#"{"net_cost":"metered","on_battery":true,"webview2_version":"110.0.1587.41"}"#,
        )
        .unwrap();
        std::env::set_var(SEAMS_ENV, &file);
        assert_eq!(net_cost(), Some(msd_components::NetCost::Metered));
        assert_eq!(on_ac_power(), Some(Some(false)));
        assert_eq!(webview2_version().as_deref(), Some("110.0.1587.41"));
        assert!(manifest_key_and_url().is_none());
        assert_eq!(app_key(), msd_diag::reg::APP_KEY);
        // Only a throw-away test key can stand in for the app's key.
        std::fs::write(&file, r#"{"registry_key":"Software\\MuteScroll\\Other"}"#).unwrap();
        assert_eq!(app_key(), msd_diag::reg::APP_KEY);
        std::fs::write(
            &file,
            r#"{"registry_key":"Software\\MuteScroll\\DesktopTest-e2e1"}"#,
        )
        .unwrap();
        assert_eq!(app_key(), r"Software\MuteScroll\DesktopTest-e2e1");
        std::fs::write(&file, r#"{"net_cost":"unmetered","on_battery":false}"#).unwrap();
        assert_eq!(net_cost(), Some(msd_components::NetCost::Unmetered));
        assert_eq!(on_ac_power(), Some(Some(true)));
        assert!(webview2_version().is_none());
        std::fs::write(&file, "not json").unwrap();
        assert!(net_cost().is_none() && on_ac_power().is_none());
        std::env::remove_var(SEAMS_ENV);
        assert!(net_cost().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
