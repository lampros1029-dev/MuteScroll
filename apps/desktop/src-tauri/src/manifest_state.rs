//! The signed manifest this run uses: the last good cached copy at start, refreshed with each
//! update check. Everything here is silent and off in a debug build without a test feed, so
//! development and CI never ask mutescroll.xyz for it.

use std::io::Read;
use std::sync::Mutex;

use crate::manifest::{self, RemoteManifest};

static CURRENT: Mutex<Option<RemoteManifest>> = Mutex::new(None);

/// The manifest key: the compiled-in slot, or in a debug build a throw-away test key from the
/// test seam (`MSD_TEST_SEAMS`, never the product slot).
pub fn public_key() -> String {
    crate::testseam::manifest_key_and_url()
        .map(|(key, _)| key)
        .unwrap_or_else(|| manifest::PUBLIC_KEY_SLOT.to_string())
}

/// Where `components.json` and its `.minisig` are read.
fn manifest_urls() -> (String, String) {
    match crate::testseam::manifest_key_and_url() {
        Some((_, url)) => (url.clone(), format!("{url}.minisig")),
        None => (
            manifest::MANIFEST_URL.to_string(),
            manifest::SIGNATURE_URL.to_string(),
        ),
    }
}

/// The manifest check runs in this build: a key is compiled in, and a debug build has a test feed.
pub fn enabled() -> bool {
    (!cfg!(debug_assertions) || crate::testseam::manifest_key_and_url().is_some())
        && manifest::key_configured(&public_key())
}

/// Load the last good cached copy (verified again). Called once at start.
pub fn load_at_start() {
    if !enabled() {
        return;
    }
    if let Some(cached) = manifest::load_cached(&crate::setup::state_dir(), &public_key()) {
        set(Some(cached));
    }
}

fn set(next: Option<RemoteManifest>) {
    if let Ok(mut guard) = CURRENT.lock() {
        *guard = next;
    }
    apply_to_components();
}

/// Hand the manifest's component rules to `msd-components` (the downloader's extra mirrors, and
/// the components the manager and the runtime must not use). The GPU denylist is read through
/// [`gpu_denied`] each time the runtime chooses a tier.
fn apply_to_components() {
    let compiled = msd_components::Manifest::compiled();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let policy = current()
        .map(|m| msd_components::remote::Policy {
            blocked: m.blocked_component_ids(&compiled),
            mirrors: m.extra_mirrors(&compiled, now).into_iter().collect(),
        })
        .unwrap_or_default();
    if !policy.blocked.is_empty() {
        tracing::warn!(blocked = ?policy.blocked, "the signed manifest blocks components");
    }
    msd_components::remote::set_policy(policy);
}

/// The manifest in use, if any.
pub fn current() -> Option<RemoteManifest> {
    CURRENT.lock().ok().and_then(|guard| guard.clone())
}

/// The compiled feature switches with anything the signed manifest turned off.
pub fn effective_flags() -> msd_components::Flags {
    let compiled = msd_components::Flags::default();
    match current() {
        Some(m) => m.apply_flags(&compiled),
        None => compiled,
    }
}

/// Component ids the signed manifest blocks (the components group decides what a block does).
pub fn blocked_components() -> Vec<String> {
    current()
        .map(|m| m.blocked_component_ids(&msd_components::Manifest::compiled()))
        .unwrap_or_default()
}

/// A graphics adapter of this PC is on the signed GPU denylist.
pub fn gpu_denied(gpus: &[msd_types::api::GpuInfo], driver: Option<&str>) -> bool {
    current().is_some_and(|m| {
        gpus.iter()
            .any(|gpu| m.gpu_denied(gpu.vendor_id, gpu.device_id, driver))
    })
}

/// What the signed manifest says for this PC, for the diagnostics file: never a key or a URL.
pub fn report(gpus: &[msd_types::api::GpuInfo]) -> serde_json::Value {
    let Some(m) = current() else {
        return serde_json::json!({ "enabled": enabled(), "in_use": false });
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let driver = gpus.iter().find_map(|g| g.driver_version.clone());
    serde_json::json!({
        "enabled": enabled(),
        "in_use": true,
        "issued_at": m.issued_at,
        "expired": m.expired(now),
        "version_blocked": m.version_blocked(env!("CARGO_PKG_VERSION")),
        "blocked_components": blocked_components(),
        "extra_mirrors": m.extra_mirrors(&msd_components::Manifest::compiled(), now).len(),
        "gpu_denied": gpu_denied(gpus, driver.as_deref()),
    })
}

fn fetch(client: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>, String> {
    let response = client.get(url).send().map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let mut bytes = Vec::new();
    response
        .take(manifest::MAX_MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > manifest::MAX_MANIFEST_BYTES {
        return Err("too large".into());
    }
    Ok(bytes)
}

/// Download, verify and accept a fresh copy. Any failure keeps the last good one.
pub fn refresh() {
    if !enabled() {
        return;
    }
    let mut net = crate::commands::components::net_config();
    if crate::testseam::manifest_key_and_url().is_some() {
        // A debug build's test feed on 127.0.0.1 (test seam only).
        net.allow_loopback_http = true;
        net.proxy = msd_components::ProxySetting::Off;
    }
    let client = match msd_components::net::build_client(&net) {
        Ok(client) => client,
        Err(err) => {
            tracing::info!("manifest not checked: {err}");
            return;
        }
    };
    let (manifest_url, signature_url) = manifest_urls();
    let fetched = fetch(&client, &manifest_url).and_then(|bytes| {
        let sig = fetch(&client, &signature_url)?;
        Ok((bytes, String::from_utf8_lossy(&sig).into_owned()))
    });
    match fetched {
        Ok((bytes, sig)) => {
            match manifest::accept(&crate::setup::state_dir(), &bytes, &sig, &public_key()) {
                Ok(fresh) => {
                    tracing::info!(issued_at = %fresh.issued_at, "signed manifest accepted");
                    set(Some(fresh));
                }
                Err(err) => tracing::warn!("signed manifest ignored: {err:?}"),
            }
        }
        Err(err) => tracing::info!("signed manifest not fetched: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The accepted manifest is one value for the whole program: these tests take turns.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn turn() -> std::sync::MutexGuard<'static, ()> {
        ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn a_debug_build_without_a_test_feed_runs_nothing_and_the_compiled_flags_apply() {
        let _turn = turn();
        assert!(!enabled());
        load_at_start();
        refresh();
        assert!(current().is_none());
        let flags = effective_flags();
        let compiled = msd_components::Flags::default();
        assert_eq!(flags.auto_update, compiled.auto_update);
        assert_eq!(flags.gpu_backend, compiled.gpu_backend);
        assert!(blocked_components().is_empty());
        assert!(!gpu_denied(&[], None));
        assert_eq!(report(&[])["in_use"], false);
    }

    #[test]
    fn a_verified_manifest_reaches_the_components_and_the_gpu_check() {
        let _turn = turn();
        let compiled = msd_components::Manifest::compiled();
        let answers = compiled.get(msd_components::STARTER_ID).unwrap();
        let embed = compiled.get(msd_components::EMBED_ID).unwrap();
        let m: RemoteManifest = serde_json::from_value(serde_json::json!({
            "schema": 1,
            "issued_at": "2026-12-24T09:00:00Z",
            "expires": "2099-01-01T00:00:00Z",
            "blocked_components": [{ "id": answers.id, "version": answers.version }],
            "components": [{
                "id": embed.id,
                "version": embed.version,
                "urls": ["https://github.com/lampros1029-dev/MuteScroll/releases/download/m/x.gguf"]
            }],
            "gpu_denylist": [{ "vendor_id": 0x8086, "driver_lt": "31.0.101.6000" }]
        }))
        .unwrap();
        set(Some(m));
        assert!(msd_components::remote::is_blocked(&answers.id));
        assert!(!msd_components::remote::is_blocked(&embed.id));
        let urls = msd_components::remote::urls_for(&embed.id, &embed.urls);
        assert_eq!(urls.len(), embed.urls.len() + 1);
        let gpu = msd_types::api::GpuInfo {
            vendor_id: 0x8086,
            driver_version: Some("31.0.101.5592".into()),
            ..Default::default()
        };
        assert!(gpu_denied(
            std::slice::from_ref(&gpu),
            gpu.driver_version.as_deref()
        ));
        assert!(!gpu_denied(
            std::slice::from_ref(&gpu),
            Some("31.0.101.6100")
        ));
        set(None);
        assert!(!msd_components::remote::is_blocked(&answers.id));
        assert_eq!(
            msd_components::remote::urls_for(&embed.id, &embed.urls),
            embed.urls
        );
    }
}
