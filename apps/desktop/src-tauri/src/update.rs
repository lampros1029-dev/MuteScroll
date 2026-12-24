//! Update checks send only the app version (D21). Installing waits for signed builds (D16): the
//! updater plugin loads only when `plugins.updater` in `tauri.conf.json` (lane L7) carries a real
//! public key, never the placeholder. Safe mode never installs updates; offline mode (Settings)
//! never loads the updater, so nothing is asked of the update feed.

use tauri::{AppHandle, Runtime};

pub fn user_agent(version: &str) -> String {
    format!("MuteScrollDesktop/{version}")
}

/// True when the updater section has endpoints and a public key that is not a placeholder.
pub fn updater_configured(section: Option<&serde_json::Value>) -> bool {
    let Some(section) = section else {
        return false;
    };
    let pubkey = section
        .get("pubkey")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let endpoints = section
        .get("endpoints")
        .and_then(|v| v.as_array())
        .is_some_and(|list| {
            !list.is_empty()
                && list
                    .iter()
                    .all(|e| e.as_str().is_some_and(|url| url.starts_with("https://")))
        });
    let placeholder = pubkey.is_empty()
        || pubkey.contains("PENDING")
        || pubkey.contains("PLACEHOLDER")
        || pubkey.len() < 40;
    endpoints && !placeholder
}

/// Why the updater stays off for this run, if it does.
pub fn off_reason(safe_mode: bool, offline: bool) -> Option<&'static str> {
    if safe_mode {
        Some("safe mode: updates are not installed")
    } else if offline {
        Some("offline mode: update checks are off")
    } else {
        None
    }
}

/// Register `tauri-plugin-updater` when it is configured with a real key.
pub fn register<R: Runtime>(app: &AppHandle<R>, safe_mode: bool, offline: bool) {
    if let Some(reason) = off_reason(safe_mode, offline) {
        tracing::info!("{reason}");
        return;
    }
    if !updater_configured(app.config().plugins.0.get("updater")) {
        tracing::info!("updater has no signing key yet; update checks are off in this build");
        return;
    }
    let builder = match tauri_plugin_updater::Builder::new().header(
        "User-Agent",
        user_agent(&app.package_info().version.to_string()),
    ) {
        Ok(builder) => builder,
        Err(err) => {
            tracing::warn!("updater header not set: {err}");
            return;
        }
    };
    if let Err(err) = app.plugin(builder.build()) {
        tracing::warn!("updater plugin not loaded: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn version_only_user_agent() {
        assert_eq!(user_agent("0.1.0"), "MuteScrollDesktop/0.1.0");
    }

    #[test]
    fn safe_and_offline_modes_keep_the_updater_off() {
        assert!(off_reason(true, false).unwrap().contains("safe mode"));
        assert!(off_reason(false, true).unwrap().contains("offline"));
        assert_eq!(off_reason(false, false), None);
    }

    #[test]
    fn placeholder_keys_keep_the_updater_off() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        // Today's config (D16: no signing keys yet) must not load the updater.
        assert!(!updater_configured(conf["plugins"].get("updater")));
        assert!(!updater_configured(None));
        let real = json!({
            "pubkey": "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEFCQ0RFRjAxMjM0NQ==",
            "endpoints": ["https://mutescroll.xyz/desktop/latest.json"]
        });
        assert!(updater_configured(Some(&real)));
        let plain_http = json!({
            "pubkey": real["pubkey"],
            "endpoints": ["http://mutescroll.xyz/desktop/latest.json"]
        });
        assert!(!updater_configured(Some(&plain_http)));
        let no_endpoints = json!({ "pubkey": real["pubkey"], "endpoints": [] });
        assert!(!updater_configured(Some(&no_endpoints)));
    }
}
