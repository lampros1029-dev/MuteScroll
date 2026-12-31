//! The signed components and flags manifest (plan 7.5): `components.json` plus `.minisig` from
//! mutescroll.xyz, signed offline with a minisign key whose public half is compiled into the
//! app ([`PUBLIC_KEY_SLOT`]). It is a separate key from the Tauri updater key.
//!
//! Rules (plan 7.5): the manifest compiled into each version pins every component id, version
//! and sha256. The remote file may only add mirrors for known components, block versions or
//! components, switch optional features off and add GPU denylist entries. It can never change a
//! hash, add a component, delete data, run code or block reading the user's own libraries. An
//! invalid signature is ignored (the last good cached copy is used); an expired manifest is
//! still honoured for blocks, and is never needed to run.
//!
//! While the slot holds the placeholder (operator gate D16), the check is off and silent: no
//! request is made and nothing is shown.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The compiled-in public key (minisign `RW…` line), made with the operator's yes on 24 December
/// 2026 (D16). The private half is offline with the operator; changing this line cuts installed
/// apps off from their manifest. Tests never put a key here; they pass their own.
pub const PUBLIC_KEY_SLOT: &str = "RWTEOP0OQlBa/60QU/p2LMy6toZwyHiOkCl5rn4NuUSMTLIN1cMEhj4U";
pub const MANIFEST_URL: &str = "https://mutescroll.xyz/desktop/components.json";
pub const SIGNATURE_URL: &str = "https://mutescroll.xyz/desktop/components.json.minisig";
/// Largest manifest or signature accepted.
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const CACHE_FILE: &str = "components.json";
const CACHE_SIG: &str = "components.json.minisig";

/// True when the slot holds a real key, not the placeholder.
pub fn key_configured(slot: &str) -> bool {
    let slot = slot.trim();
    !slot.is_empty()
        && !slot.contains("PENDING")
        && !slot.contains("PLACEHOLDER")
        && minisign_verify::PublicKey::from_base64(slot).is_ok()
}

/// A mirror addition for a component the app already knows (same id and version).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirrorAddition {
    pub id: String,
    pub version: String,
    #[serde(default)]
    pub urls: Vec<String>,
    #[serde(default)]
    pub parts: Vec<serde_json::Value>,
}

/// A component version (or file hash) the app must not use.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedComponent {
    pub id: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Feature switches. A remote value can only turn a feature off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteFlags {
    #[serde(default)]
    pub oauth_import: Option<bool>,
    #[serde(default)]
    pub reranker: Option<bool>,
    /// `false` (or `"off"`/`"cpu"`) turns GPU answers off.
    #[serde(default)]
    pub gpu_backend: Option<serde_json::Value>,
    #[serde(default)]
    pub local_http: Option<bool>,
    #[serde(default)]
    pub auto_update: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuDeny {
    pub vendor_id: u32,
    #[serde(default)]
    pub device_id: Option<u32>,
    /// Driver versions below this one are denied (dotted numbers).
    #[serde(default)]
    pub driver_lt: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteManifest {
    pub schema: u32,
    pub issued_at: String,
    pub expires: String,
    #[serde(default)]
    pub min_supported: Option<String>,
    #[serde(default)]
    pub blocked_versions: Vec<String>,
    #[serde(default)]
    pub components: Vec<MirrorAddition>,
    #[serde(default)]
    pub blocked_components: Vec<BlockedComponent>,
    #[serde(default)]
    pub flags: RemoteFlags,
    #[serde(default)]
    pub gpu_denylist: Vec<GpuDeny>,
    #[serde(default)]
    pub client_catalog: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    /// The public key slot holds the placeholder.
    NoKey,
    BadSignature(String),
    BadManifest(String),
    /// Older than the copy already accepted (rollback attempt or stale cache).
    Older,
}

/// `YYYY-MM-DDTHH:MM:SSZ` → Unix seconds.
pub fn parse_utc(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[19] != b'Z' {
        return None;
    }
    let num = |range: std::ops::Range<usize>| -> Option<i64> { text.get(range)?.parse().ok() };
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hh, mm, ss) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    // Days from civil (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// Verify `bytes` against `signature` with `public_key` (minisign, pre-hashed only), then parse.
pub fn verify(
    bytes: &[u8],
    signature: &str,
    public_key: &str,
) -> Result<RemoteManifest, ManifestError> {
    if !key_configured(public_key) {
        return Err(ManifestError::NoKey);
    }
    if bytes.len() > MAX_MANIFEST_BYTES || signature.len() > 4096 {
        return Err(ManifestError::BadManifest("too large".into()));
    }
    let key = minisign_verify::PublicKey::from_base64(public_key.trim())
        .map_err(|e| ManifestError::BadSignature(e.to_string()))?;
    let sig = minisign_verify::Signature::decode(signature)
        .map_err(|e| ManifestError::BadSignature(e.to_string()))?;
    // Legacy (not pre-hashed) signatures are refused.
    key.verify(bytes, &sig, false)
        .map_err(|e| ManifestError::BadSignature(e.to_string()))?;
    let manifest: RemoteManifest =
        serde_json::from_slice(bytes).map_err(|e| ManifestError::BadManifest(e.to_string()))?;
    if manifest.schema != 1 {
        return Err(ManifestError::BadManifest(format!(
            "schema {} is not known",
            manifest.schema
        )));
    }
    let issued = parse_utc(&manifest.issued_at)
        .ok_or_else(|| ManifestError::BadManifest("issued_at".into()))?;
    let expires =
        parse_utc(&manifest.expires).ok_or_else(|| ManifestError::BadManifest("expires".into()))?;
    if expires <= issued {
        return Err(ManifestError::BadManifest(
            "expires before issued_at".into(),
        ));
    }
    Ok(manifest)
}

impl RemoteManifest {
    pub fn issued_unix(&self) -> i64 {
        parse_utc(&self.issued_at).unwrap_or(0)
    }

    pub fn expired(&self, now_unix: i64) -> bool {
        parse_utc(&self.expires).is_none_or(|e| now_unix >= e)
    }

    /// The running version is blocked: listed in `blocked_versions`, or below `min_supported`.
    /// Honoured also when the manifest has expired.
    pub fn version_blocked(&self, current: &str) -> bool {
        let Ok(current) = semver::Version::parse(current) else {
            return false;
        };
        let listed = self
            .blocked_versions
            .iter()
            .filter_map(|v| semver::Version::parse(v.trim()).ok())
            .any(|v| v == current);
        let below = self
            .min_supported
            .as_deref()
            .and_then(|v| semver::Version::parse(v.trim()).ok())
            .is_some_and(|min| current < min);
        listed || below
    }

    /// Effective feature switches: the compiled defaults, with features the remote file turns
    /// off switched off. A remote `true` never turns on a feature the build has off.
    pub fn apply_flags(&self, compiled: &msd_components::Flags) -> msd_components::Flags {
        let keep = |on: bool, remote: Option<bool>| on && remote.unwrap_or(true);
        let gpu_remote = self.flags.gpu_backend.as_ref().map(|v| match v {
            serde_json::Value::Bool(b) => *b,
            serde_json::Value::String(s) => !matches!(s.as_str(), "off" | "cpu" | "none"),
            _ => true,
        });
        msd_components::Flags {
            oauth_import: keep(compiled.oauth_import, self.flags.oauth_import),
            reranker: keep(compiled.reranker, self.flags.reranker),
            gpu_backend: keep(compiled.gpu_backend, gpu_remote),
            local_http: keep(compiled.local_http, self.flags.local_http),
            auto_update: keep(compiled.auto_update, self.flags.auto_update),
        }
    }

    /// Components (by id) the app must not use, only for components the compiled manifest has,
    /// matched by version or by file hash. `flags.reranker: false` blocks the ranking model.
    pub fn blocked_component_ids(&self, compiled: &msd_components::Manifest) -> Vec<String> {
        let mut out = Vec::new();
        for block in &self.blocked_components {
            let Some(known) = compiled.get(&block.id) else {
                continue;
            };
            let by_version = block.version.as_deref() == Some(known.version.as_str());
            let by_hash = block
                .sha256
                .as_deref()
                .is_some_and(|h| h.eq_ignore_ascii_case(&known.sha256));
            let whole = block.version.is_none() && block.sha256.is_none();
            if (by_version || by_hash || whole) && !out.contains(&known.id) {
                out.push(known.id.clone());
            }
        }
        if self.flags.reranker == Some(false) {
            if let Some(c) = compiled.by_role(msd_components::Role::Rerank) {
                if !out.contains(&c.id) {
                    out.push(c.id.clone());
                }
            }
        }
        out
    }

    /// Extra download addresses for known components (same id and version, https only). Not
    /// used once the manifest has expired.
    pub fn extra_mirrors(
        &self,
        compiled: &msd_components::Manifest,
        now_unix: i64,
    ) -> Vec<(String, Vec<String>)> {
        if self.expired(now_unix) {
            return Vec::new();
        }
        self.components
            .iter()
            .filter(|m| {
                compiled
                    .get(&m.id)
                    .is_some_and(|known| known.version == m.version)
            })
            .map(|m| {
                let urls = m
                    .urls
                    .iter()
                    .filter(|u| u.starts_with("https://") && u.len() <= 2048)
                    .cloned()
                    .collect();
                (m.id.clone(), urls)
            })
            .filter(|(_, urls): &(String, Vec<String>)| !urls.is_empty())
            .collect()
    }

    /// A graphics adapter on the denylist (vendor, optional device, optional driver floor).
    pub fn gpu_denied(&self, vendor_id: u32, device_id: u32, driver: Option<&str>) -> bool {
        self.gpu_denylist.iter().any(|deny| {
            deny.vendor_id == vendor_id
                && deny.device_id.is_none_or(|d| d == device_id)
                && match (&deny.driver_lt, driver) {
                    (None, _) => true,
                    (Some(floor), Some(have)) => version_lt(have, floor),
                    // An unknown driver version is not denied by a driver rule.
                    (Some(_), None) => false,
                }
        })
    }
}

/// Dotted number comparison (`31.0.101.5592` < `31.0.101.6000`).
pub fn version_lt(have: &str, floor: &str) -> bool {
    let parts = |s: &str| -> Vec<u64> {
        s.split(['.', '-'])
            .map(|p| p.trim().parse().unwrap_or(0))
            .collect()
    };
    let (a, b) = (parts(have), parts(floor));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x < y;
        }
    }
    false
}

/// The cached copy in `state_dir` (`components.json` + `.minisig`), re-verified on load.
pub fn load_cached(state_dir: &Path, public_key: &str) -> Option<RemoteManifest> {
    let bytes = std::fs::read(state_dir.join(CACHE_FILE)).ok()?;
    let sig = std::fs::read_to_string(state_dir.join(CACHE_SIG)).ok()?;
    verify(&bytes, &sig, public_key).ok()
}

/// Accept a freshly downloaded manifest: verified, and not older than the cached one. On
/// success the raw bytes and signature replace the cache. On any error the cache is kept.
pub fn accept(
    state_dir: &Path,
    bytes: &[u8],
    signature: &str,
    public_key: &str,
) -> Result<RemoteManifest, ManifestError> {
    let fresh = verify(bytes, signature, public_key)?;
    if let Some(cached) = load_cached(state_dir, public_key) {
        if fresh.issued_unix() < cached.issued_unix() {
            return Err(ManifestError::Older);
        }
    }
    std::fs::create_dir_all(state_dir).map_err(|e| ManifestError::BadManifest(e.to_string()))?;
    let write = |name: &str, data: &[u8]| -> Result<(), ManifestError> {
        let path: PathBuf = state_dir.join(name);
        let tmp = state_dir.join(format!("{name}.tmp"));
        std::fs::write(&tmp, data).map_err(|e| ManifestError::BadManifest(e.to_string()))?;
        std::fs::rename(&tmp, &path).map_err(|e| ManifestError::BadManifest(e.to_string()))
    };
    write(CACHE_SIG, signature.as_bytes())?;
    write(CACHE_FILE, bytes)?;
    Ok(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use manifest_sign::{trusted_comment, KeyPair};

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("MSD_TEST_SCRATCH")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join(format!(
            "msd-manifest-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    /// Signed with a throw-away key made in memory for this test (never the product key).
    fn signed(key: &KeyPair, json: &str) -> (Vec<u8>, String) {
        let sig = key
            .sign(json.as_bytes(), &trusted_comment(1, "components.json"))
            .unwrap();
        (json.as_bytes().to_vec(), sig)
    }

    const BASE: &str =
        r#"{"schema":1,"issued_at":"2026-12-24T09:00:00Z","expires":"2027-03-24T09:00:00Z"}"#;

    #[test]
    fn the_compiled_slot_is_the_operators_key_and_refuses_any_other_signer() {
        assert!(key_configured(PUBLIC_KEY_SLOT));
        let key = KeyPair::generate().unwrap();
        let (bytes, sig) = signed(&key, BASE);
        assert!(matches!(
            verify(&bytes, &sig, PUBLIC_KEY_SLOT),
            Err(ManifestError::BadSignature(_))
        ));
        // Without a key nothing is accepted.
        assert!(!key_configured("KEY_PENDING"));
        assert_eq!(
            verify(&bytes, &sig, "KEY_PENDING"),
            Err(ManifestError::NoKey)
        );
        // The updater key in tauri.conf.json (base64 of its .pub file) is a different key.
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater = conf["plugins"]["updater"]["pubkey"].as_str().unwrap();
        assert!(!updater.contains(PUBLIC_KEY_SLOT) && !updater.contains("PENDING"));
    }

    #[test]
    fn only_a_valid_signature_from_the_right_key_is_accepted() {
        let key = KeyPair::generate().unwrap();
        let other = KeyPair::generate().unwrap();
        let (bytes, sig) = signed(&key, BASE);
        let ok = verify(&bytes, &sig, &key.public_key_base64()).unwrap();
        assert_eq!(ok.issued_at, "2026-12-24T09:00:00Z");
        assert!(matches!(
            verify(&bytes, &sig, &other.public_key_base64()),
            Err(ManifestError::BadSignature(_))
        ));
        let mut tampered = bytes.clone();
        tampered[10] ^= 1;
        assert!(matches!(
            verify(&tampered, &sig, &key.public_key_base64()),
            Err(ManifestError::BadSignature(_))
        ));
        let (bad, bad_sig) = signed(
            &key,
            r#"{"schema":2,"issued_at":"2026-12-24T09:00:00Z","expires":"2027-03-24T09:00:00Z"}"#,
        );
        assert!(matches!(
            verify(&bad, &bad_sig, &key.public_key_base64()),
            Err(ManifestError::BadManifest(_))
        ));
    }

    #[test]
    fn blocks_hold_after_expiry_and_flags_only_switch_features_off() {
        let m: RemoteManifest = serde_json::from_str(
            r#"{"schema":1,"issued_at":"2026-12-24T09:00:00Z","expires":"2026-12-25T09:00:00Z",
                "min_supported":"0.1.2","blocked_versions":["0.2.0"],
                "flags":{"reranker":true,"gpu_backend":"cpu","oauth_import":true,"auto_update":false}}"#,
        )
        .unwrap();
        let later = parse_utc("2027-06-01T00:00:00Z").unwrap();
        assert!(m.expired(later));
        assert!(m.version_blocked("0.1.0"), "below min_supported");
        assert!(m.version_blocked("0.2.0"), "listed");
        assert!(!m.version_blocked("0.2.1"));
        assert!(!m.version_blocked("not a version"));
        let compiled = msd_components::Flags::default();
        let flags = m.apply_flags(&compiled);
        assert!(flags.reranker);
        assert!(
            !flags.oauth_import,
            "a remote true never turns on what the build has off (no account sign-in in v1)"
        );
        assert!(!flags.gpu_backend);
        assert!(!flags.auto_update);
        assert_eq!(flags.local_http, compiled.local_http);
    }

    #[test]
    fn components_can_be_blocked_and_mirrored_only_when_known() {
        let compiled = msd_components::Manifest::compiled();
        let known = &compiled.components[0];
        let json = format!(
            r#"{{"schema":1,"issued_at":"2026-12-24T09:00:00Z","expires":"2027-03-24T09:00:00Z",
                "blocked_components":[{{"id":"{id}","version":"{ver}"}},{{"id":"new-thing"}},{{"id":"{id}","version":"0.0.0-other"}}],
                "components":[{{"id":"{id}","version":"{ver}","urls":["https://mirror.example/a","http://plain.example/b"]}},
                              {{"id":"new-thing","version":"1","urls":["https://x.example/c"]}},
                              {{"id":"{id}","version":"9.9.9","urls":["https://x.example/d"]}}]}}"#,
            id = known.id,
            ver = known.version
        );
        let m: RemoteManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(m.blocked_component_ids(&compiled), vec![known.id.clone()]);
        let now = parse_utc("2027-01-01T00:00:00Z").unwrap();
        assert_eq!(
            m.extra_mirrors(&compiled, now),
            vec![(
                known.id.clone(),
                vec!["https://mirror.example/a".to_string()]
            )]
        );
        // An expired manifest adds no mirrors.
        let after = parse_utc("2027-04-01T00:00:00Z").unwrap();
        assert!(m.extra_mirrors(&compiled, after).is_empty());
        let by_hash: RemoteManifest = serde_json::from_str(&format!(
            r#"{{"schema":1,"issued_at":"2026-12-24T09:00:00Z","expires":"2027-03-24T09:00:00Z",
                "blocked_components":[{{"id":"{}","sha256":"{}"}}]}}"#,
            known.id,
            known.sha256.to_uppercase()
        ))
        .unwrap();
        assert_eq!(
            by_hash.blocked_component_ids(&compiled),
            vec![known.id.clone()]
        );
    }

    #[test]
    fn the_reranker_switch_blocks_the_ranking_model() {
        let compiled = msd_components::Manifest::compiled();
        let with = |flags: &str| -> RemoteManifest {
            serde_json::from_str(&format!(
                r#"{{"schema":1,"issued_at":"2026-12-24T09:00:00Z","expires":"2027-03-24T09:00:00Z","flags":{flags}}}"#
            ))
            .unwrap()
        };
        let off = with(r#"{"reranker":false}"#);
        assert!(!off.apply_flags(&Default::default()).reranker);
        assert_eq!(
            off.blocked_component_ids(&compiled),
            vec![msd_components::RERANK_ID.to_string()]
        );
        for flags in [r#"{"reranker":true}"#, "{}"] {
            assert!(with(flags).blocked_component_ids(&compiled).is_empty());
        }
    }

    #[test]
    fn gpu_denylist_matches_vendor_device_and_driver_floor() {
        let m: RemoteManifest = serde_json::from_str(
            r#"{"schema":1,"issued_at":"2026-12-24T09:00:00Z","expires":"2027-03-24T09:00:00Z",
                "gpu_denylist":[{"vendor_id":32902,"device_id":18056,"driver_lt":"31.0.101.6000"},{"vendor_id":4098}]}"#,
        )
        .unwrap();
        assert!(m.gpu_denied(0x8086, 18056, Some("31.0.101.5592")));
        assert!(!m.gpu_denied(0x8086, 18056, Some("31.0.101.6000")));
        assert!(!m.gpu_denied(0x8086, 18056, None));
        assert!(!m.gpu_denied(0x8086, 1, Some("1.0")));
        assert!(m.gpu_denied(0x1002, 7, None), "a whole vendor");
        assert!(!m.gpu_denied(0x10de, 7, None));
        assert!(version_lt("1.2", "1.10"));
        assert!(!version_lt("2.0", "1.10"));
    }

    #[test]
    fn the_cache_keeps_the_last_good_copy_and_refuses_rollback() {
        let dir = scratch("cache");
        let key = KeyPair::generate().unwrap();
        let pk = key.public_key_base64();
        let (newer, newer_sig) = signed(
            &key,
            r#"{"schema":1,"issued_at":"2026-12-24T09:00:00Z","expires":"2027-03-24T09:00:00Z","blocked_versions":["0.1.0"]}"#,
        );
        accept(&dir, &newer, &newer_sig, &pk).unwrap();
        assert!(load_cached(&dir, &pk).unwrap().version_blocked("0.1.0"));
        // An older, validly signed copy is refused and the cache stays.
        let (older, older_sig) = signed(
            &key,
            r#"{"schema":1,"issued_at":"2026-12-01T09:00:00Z","expires":"2027-03-24T09:00:00Z"}"#,
        );
        assert_eq!(
            accept(&dir, &older, &older_sig, &pk),
            Err(ManifestError::Older)
        );
        // A bad signature is ignored; the last good copy is still used.
        assert!(accept(&dir, &newer, "untrusted comment: x\nAAAA\n", &pk).is_err());
        assert!(load_cached(&dir, &pk).unwrap().version_blocked("0.1.0"));
        // A cache edited on disk no longer verifies, so it is not used.
        std::fs::write(dir.join(CACHE_FILE), BASE).unwrap();
        assert!(load_cached(&dir, &pk).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn utc_times_parse() {
        assert_eq!(parse_utc("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_utc("2026-12-24T09:00:00Z"), Some(1_798_102_800));
        assert_eq!(parse_utc("2026-13-24T09:00:00Z"), None);
        assert_eq!(parse_utc("2026-12-24 09:00:00Z"), None);
    }
}
