//! Updates (plan 7.5, D16, D21, D29).
//!
//! - Checks send only the app version in the User-Agent (D21): no id, no bucket.
//! - A check runs at start and every 24 h while the Settings switch is on. Offline mode and safe
//!   mode turn checks off; safe mode never installs.
//! - Installing waits for signed builds (D16): the updater plugin loads only when
//!   `plugins.updater` in `tauri.conf.json` carries a real public key, never the placeholder.
//!   Until then the update check is off and silent.
//! - Staged rollout without identifiers: a random local `install_id`, bucket =
//!   `sha256(install_id)[0] % 100`; an update is taken only when bucket < `rollout_pct` from the
//!   update's raw JSON (tauri-plugin-updater 2.14 exposes it as `Update::raw_json`).
//! - Fallback rule: the GitHub copy is read only after mutescroll.xyz has been unreachable for
//!   more than 7 days, and installs only when the running version is blocked.
//! - Download in the background; install when the user closes the app or clicks "Install now",
//!   never during an answer, an import or a download. An online backup of `catalog.sqlite`
//!   comes first (the new version may migrate it), and the installer is kept so the next
//!   version can offer "Reinstall previous version".

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Runtime};

pub const PRIMARY_ENDPOINT: &str = "https://mutescroll.xyz/desktop/latest.json";
pub const FALLBACK_ENDPOINT: &str =
    "https://github.com/lampros1029-dev/MuteScroll/releases/latest/download/latest.json";
/// Where "Reinstall previous version" sends people when no older installer was kept.
pub const RELEASES_PAGE: &str = "https://github.com/lampros1029-dev/MuteScroll/releases";
/// The GitHub copy is consulted only after the primary feed failed for this long.
pub const FALLBACK_AFTER_SECS: u64 = 7 * 24 * 3600;
pub const CHECK_EVERY_SECS: u64 = 24 * 3600;
/// Sent to the page whenever the update status changes (payload: [`UpdateStatus`]).
pub const UPDATE_EVENT: &str = "app://update";
/// `UpdateStatus.state` values.
pub const UPDATE_STATES: &[&str] = &[
    "idle",
    "checking",
    "up_to_date",
    "not_yet",
    "downloading",
    "ready",
    "held",
    "installing",
    "error",
];
/// `UpdateStatus.off_reason` values.
pub const UPDATE_OFF_REASONS: &[&str] = &["unsigned_build", "offline", "safe_mode", "switched_off"];
/// `UpdateStatus.error_kind` values (check errors and "Install now" refusals).
pub const UPDATE_ERROR_KINDS: &[&str] = &[
    "network",
    "signature",
    "disk",
    "other",
    "answer",
    "import",
    "download",
    "backup",
    "nothing",
    "installing",
    "safe_mode",
];
const STATE_FILE: &str = "update.json";
const INSTALL_ID_FILE: &str = "install_id";
/// Installers kept in `DATA_ROOT\updates` (the pending one, this version's and the previous).
const KEEP_INSTALLERS: usize = 3;
/// Catalog copies kept in `DATA_ROOT\backups\pre-update`.
const KEEP_SNAPSHOTS: usize = 2;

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
                    .all(|e| e.as_str().is_some_and(endpoint_allowed))
        });
    let placeholder = pubkey.is_empty()
        || pubkey.contains("PENDING")
        || pubkey.contains("PLACEHOLDER")
        || pubkey.len() < 40;
    endpoints && !placeholder
}

/// An update feed address this build accepts: `https://` always; a loopback `http://127.0.0.1`
/// feed only in a debug build (the native E2E harness builds with a temporary `--config` that
/// is never committed; the shipping `tauri.conf.json` keeps its https feeds and real key).
pub fn endpoint_allowed(url: &str) -> bool {
    url.starts_with("https://")
        || (cfg!(debug_assertions)
            && (url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:")))
}

/// A debug build checks only a loopback test feed, so development and CI never ask the public
/// feeds. A release build checks its configured feeds.
pub fn checks_in_this_build(section: Option<&serde_json::Value>, debug: bool) -> bool {
    !debug
        || section
            .and_then(|s| s.get("endpoints"))
            .and_then(|v| v.as_array())
            .is_some_and(|list| {
                !list.is_empty()
                    && list
                        .iter()
                        .all(|e| e.as_str().is_some_and(|u| u.starts_with("http://")))
            })
}

/// The feed for `source`: the configured endpoint (the first is the primary, the second the
/// GitHub fallback), else the compiled-in address.
pub fn endpoint_for(section: Option<&serde_json::Value>, source: Source) -> String {
    let index = match source {
        Source::Primary => 0,
        Source::Fallback => 1,
    };
    section
        .and_then(|s| s.get("endpoints"))
        .and_then(|v| v.as_array())
        .and_then(|list| list.get(index))
        .and_then(|v| v.as_str())
        .filter(|url| endpoint_allowed(url))
        .map(str::to_string)
        .unwrap_or_else(|| source.endpoint().to_string())
}

/// Why update checks stay off for this run, if they do (a stable id the UI translates).
pub fn off_reason(safe_mode: bool, offline: bool) -> Option<&'static str> {
    if safe_mode {
        Some("safe_mode")
    } else if offline {
        Some("offline")
    } else {
        None
    }
}

// ---------------------------------------------------------------- rollout

/// The random local id (32 hex characters), created on first use. It never leaves the PC.
pub fn install_id(state_dir: &Path) -> String {
    let path = state_dir.join(INSTALL_ID_FILE);
    if let Ok(text) = std::fs::read_to_string(&path) {
        let text = text.trim();
        if text.len() == 32 && text.chars().all(|c| c.is_ascii_hexdigit()) {
            return text.to_ascii_lowercase();
        }
    }
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        // No random source: a time-based id still spreads installs across buckets.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        bytes = nanos.to_le_bytes();
    }
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let _ = std::fs::create_dir_all(state_dir);
    let _ = std::fs::write(&path, &id);
    id
}

/// `sha256(install_id)[0] % 100`.
pub fn rollout_bucket(install_id: &str) -> u8 {
    Sha256::digest(install_id.as_bytes())[0] % 100
}

/// `rollout_pct` from the update's raw JSON, 0 to 100. Missing or invalid reads as 0, so a feed
/// without the field never starts a rollout by itself.
pub fn rollout_pct(raw: &serde_json::Value) -> u8 {
    raw.get("rollout_pct")
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.0) as u64)))
        .map(|pct| pct.min(100) as u8)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Primary,
    Fallback,
}

impl Source {
    pub fn endpoint(self) -> &'static str {
        match self {
            Source::Primary => PRIMARY_ENDPOINT,
            Source::Fallback => FALLBACK_ENDPOINT,
        }
    }
}

/// What the client does with an offered update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Take,
    /// This install's bucket is not in the rollout yet.
    NotYet,
    /// The GitHub copy offers an update but the running version is not blocked.
    FallbackOnlyWhenBlocked,
}

/// The rollout rule. A blocked running version takes any offered update.
pub fn decide(source: Source, bucket: u8, pct: u8, blocked: bool) -> Verdict {
    if blocked {
        return Verdict::Take;
    }
    match source {
        Source::Fallback => Verdict::FallbackOnlyWhenBlocked,
        Source::Primary if bucket < pct => Verdict::Take,
        Source::Primary => Verdict::NotYet,
    }
}

// ---------------------------------------------------------------- persisted state

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedInstaller {
    pub version: String,
    pub file: String,
    pub sha256: String,
    /// The release JSON it came with, so "Reinstall previous version" can check the file against
    /// the updater signature again before it runs it.
    #[serde(default)]
    pub raw_json: Option<serde_json::Value>,
}

impl CachedInstaller {
    /// The file is the one name the app writes for that version, inside `updates\` (an edited
    /// `update.json` cannot point delete or run at another path, R1-W3-02).
    pub fn named_right(&self) -> bool {
        installer_file_name(&self.version).as_deref() == Some(self.file.as_str())
    }

    pub fn path_in(&self, updates_dir: &Path) -> Option<PathBuf> {
        installer_file_name(&self.version).map(|name| updates_dir.join(name))
    }
}

/// `state\update.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateState {
    /// Unix seconds of the last check attempt.
    #[serde(default)]
    pub last_check_at: Option<u64>,
    /// Unix seconds when mutescroll.xyz last answered.
    #[serde(default)]
    pub last_primary_ok_at: Option<u64>,
    /// Unix seconds of the first failure since the primary last answered.
    #[serde(default)]
    pub primary_failing_since: Option<u64>,
    #[serde(default)]
    pub installers: Vec<CachedInstaller>,
    /// The downloaded update's raw JSON (restored after a restart, verified again on install).
    #[serde(default)]
    pub pending_raw_json: Option<serde_json::Value>,
    /// The version the person left with "Reinstall previous version": it does not come back by
    /// itself, only with "Check now" or as a newer version.
    #[serde(default)]
    pub held_back: Option<String>,
}

impl UpdateState {
    pub fn load(state_dir: &Path) -> Self {
        let mut state: Self = std::fs::read(state_dir.join(STATE_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        state.installers.retain(CachedInstaller::named_right);
        state
    }

    pub fn save(&self, state_dir: &Path) {
        let _ = std::fs::create_dir_all(state_dir);
        let tmp = state_dir.join(format!("{STATE_FILE}.tmp"));
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(&tmp, state_dir.join(STATE_FILE));
            }
        }
    }

    /// A check is due: never checked, or the last one is 24 h old (or in the future).
    pub fn check_due(&self, now: u64) -> bool {
        self.last_check_at
            .is_none_or(|last| now < last || now - last >= CHECK_EVERY_SECS)
    }

    /// Primary first; the GitHub copy only after the primary failed for more than 7 days.
    pub fn sources(&self, now: u64) -> Vec<Source> {
        let failing_long = self
            .primary_failing_since
            .is_some_and(|since| now.saturating_sub(since) > FALLBACK_AFTER_SECS);
        if failing_long {
            vec![Source::Primary, Source::Fallback]
        } else {
            vec![Source::Primary]
        }
    }

    pub fn record_primary(&mut self, reachable: bool, now: u64) {
        if reachable {
            self.last_primary_ok_at = Some(now);
            self.primary_failing_since = None;
        } else if self.primary_failing_since.is_none() {
            self.primary_failing_since = Some(now);
        }
    }

    /// Remember an installer kept in `updates_dir`; the oldest beyond three are deleted.
    pub fn keep_installer(&mut self, updates_dir: &Path, installer: CachedInstaller) {
        self.installers.retain(CachedInstaller::named_right);
        if !installer.named_right() {
            return;
        }
        self.installers.retain(|i| i.version != installer.version);
        self.installers.push(installer);
        self.installers
            .sort_by(|a, b| version_order(&a.version, &b.version));
        while self.installers.len() > KEEP_INSTALLERS {
            let old = self.installers.remove(0);
            if let Some(path) = old.path_in(updates_dir) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// "Reinstall previous version" ran on `version`: forget its download, or the older version
    /// would install it again when it closes, and leave it out of the checks that run alone.
    /// After a second step back the newest version left stays the one held.
    pub fn hold_back(&mut self, version: &str) {
        self.pending_raw_json = None;
        let newer = self
            .held_back
            .take()
            .filter(|held| version_order(held, version).is_gt());
        self.held_back = Some(newer.unwrap_or_else(|| version.to_string()));
    }

    /// Whether a check may download `offered`. `by_hand`: the person pressed "Check now".
    /// `blocked`: the version in use has a known problem, so any other one is better.
    pub fn takes(&self, offered: &str, by_hand: bool, blocked: bool) -> bool {
        by_hand
            || blocked
            || self
                .held_back
                .as_deref()
                .is_none_or(|held| version_order(offered, held).is_gt())
    }

    /// The newest kept installer older than `current` whose file still matches its hash.
    pub fn previous_installer(&self, updates_dir: &Path, current: &str) -> Option<CachedInstaller> {
        let current = semver::Version::parse(current).ok()?;
        self.installers
            .iter()
            .filter(|i| i.named_right())
            .filter(|i| semver::Version::parse(&i.version).is_ok_and(|v| v < current))
            .filter(|i| {
                i.path_in(updates_dir)
                    .and_then(|path| std::fs::read(path).ok())
                    .is_some_and(|bytes| sha256_hex(&bytes) == i.sha256)
            })
            .max_by(|a, b| version_order(&a.version, &b.version))
            .cloned()
    }
}

fn version_order(a: &str, b: &str) -> std::cmp::Ordering {
    match (semver::Version::parse(a), semver::Version::parse(b)) {
        (Ok(a), Ok(b)) => a.cmp(&b),
        _ => a.cmp(b),
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `MuteScrollDesktop_<version>_x64-setup.exe`, for a version that is plain semver text.
pub fn installer_file_name(version: &str) -> Option<String> {
    semver::Version::parse(version)
        .ok()
        .map(|v| format!("MuteScrollDesktop_{v}_x64-setup.exe"))
}

/// The work that holds an install back, if any: an answer, an import or a download.
pub fn install_blocker(running: &[&str]) -> Option<&'static str> {
    if running.iter().any(|k| matches!(*k, "answer" | "summary")) {
        Some("answer")
    } else if running.contains(&"import") {
        Some("import")
    } else if running.contains(&"download") {
        Some("download")
    } else if running.contains(&"backup") {
        Some("backup")
    } else {
        None
    }
}

/// Keep the newest `keep` files named `catalog-from-*.sqlite` in `dir`.
fn prune_snapshots(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("catalog-from-") && n.ends_with(".sqlite"))
        })
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    files.sort();
    if files.len() > keep {
        for (_, old) in &files[..files.len() - keep] {
            let _ = std::fs::remove_file(old);
        }
    }
}

/// The online catalog backup before an update installs (the next version may migrate it).
pub fn snapshot_catalog(root: &Path, version: &str) -> Result<PathBuf, String> {
    let dir = msd_types::paths::backups_dir(root).join("pre-update");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dest = dir.join(format!("catalog-from-{version}.sqlite"));
    let catalog = msd_types::paths::catalog_db(root);
    if catalog.is_file() {
        msd_engine::backup::snapshot_sqlite(&catalog, &dest)?;
    }
    prune_snapshots(&dir, KEEP_SNAPSHOTS);
    Ok(dest)
}

/// The catalog copy made by `version` just before it installed the next one.
pub fn snapshot_for(root: &Path, version: &str) -> Option<PathBuf> {
    let path = msd_types::paths::backups_dir(root)
        .join("pre-update")
        .join(format!("catalog-from-{version}.sqlite"));
    path.is_file().then_some(path)
}

// ---------------------------------------------------------------- status for the UI

/// `update_status` / `app://update`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateStatus {
    /// The Settings switch "Check for updates automatically".
    pub enabled: bool,
    /// Why no check runs: `unsigned_build` (D16), `offline`, `safe_mode`, `switched_off`.
    pub off_reason: Option<String>,
    /// `idle`, `checking`, `up_to_date`, `not_yet`, `downloading`, `ready`, `installing`, `error`.
    pub state: String,
    pub current_version: String,
    /// Unix milliseconds of the last check attempt.
    pub last_check_at: Option<u64>,
    /// The version on offer (downloading or ready).
    pub version: Option<String>,
    pub notes_url: Option<String>,
    pub progress: Option<u8>,
    /// The running version is on the blocked list or below the minimum (signed manifest).
    pub blocked: bool,
    /// `network`, `signature`, `disk`, `other`.
    pub error_kind: Option<String>,
    /// What holds "Install now" back: `answer`, `import`, `download`, `backup`.
    pub waits_for: Option<String>,
    /// A kept installer of the previous version exists (else Repair opens the releases page).
    pub previous_version: Option<String>,
}

struct Pending {
    update: tauri_plugin_updater::Update,
    file: PathBuf,
}

static STATUS: Mutex<Option<UpdateStatus>> = Mutex::new(None);
static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
static REGISTERED: AtomicBool = AtomicBool::new(false);
static CHECKING: AtomicBool = AtomicBool::new(false);
static INSTALLING: AtomicBool = AtomicBool::new(false);

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn updates_dir() -> PathBuf {
    crate::setup::data_root().join("updates")
}

fn current_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// The running version is blocked by the signed manifest (last good copy).
fn version_blocked() -> bool {
    crate::manifest_state::current().is_some_and(|m| m.version_blocked(&current_version()))
}

/// Why checks are off right now, if they are.
fn current_off_reason() -> Option<&'static str> {
    let settings = crate::setup::current_settings();
    if let Some(reason) = off_reason(crate::setup::mode().safe_mode, settings.offline) {
        return Some(reason);
    }
    if !REGISTERED.load(Ordering::SeqCst) {
        return Some("unsigned_build");
    }
    if !settings.update_checks {
        return Some("switched_off");
    }
    None
}

/// The current status (fresh fields every call).
pub fn status() -> UpdateStatus {
    let state = UpdateState::load(&crate::setup::state_dir());
    let mut status = STATUS
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
        .unwrap_or_else(|| UpdateStatus {
            state: "idle".to_string(),
            ..UpdateStatus::default()
        });
    status.enabled = crate::setup::current_settings().update_checks;
    status.off_reason = current_off_reason().map(str::to_string);
    debug_assert!(status
        .off_reason
        .as_deref()
        .is_none_or(|r| UPDATE_OFF_REASONS.contains(&r)));
    status.current_version = current_version();
    status.last_check_at = state.last_check_at.map(|s| s * 1000);
    status.blocked = version_blocked();
    status.waits_for = install_blocker(&crate::headless::running_kinds()).map(str::to_string);
    status.previous_version = state
        .previous_installer(&updates_dir(), &current_version())
        .map(|i| i.version);
    status
}

fn set_status<R: Runtime>(app: &AppHandle<R>, change: impl FnOnce(&mut UpdateStatus)) {
    if let Ok(mut guard) = STATUS.lock() {
        let mut next = guard.clone().unwrap_or_else(|| UpdateStatus {
            state: "idle".to_string(),
            ..UpdateStatus::default()
        });
        change(&mut next);
        debug_assert!(UPDATE_STATES.contains(&next.state.as_str()));
        debug_assert!(next
            .error_kind
            .as_deref()
            .is_none_or(|k| UPDATE_ERROR_KINDS.contains(&k)));
        *guard = Some(next);
    }
    let _ = app.emit(UPDATE_EVENT, status());
}

/// Register `tauri-plugin-updater` when it is configured with a real key (never in safe mode).
pub fn register<R: Runtime>(app: &AppHandle<R>, safe_mode: bool, offline: bool) {
    if safe_mode {
        tracing::info!("safe mode: updates are not installed");
        return;
    }
    if offline {
        tracing::info!("offline mode: update checks are off");
    }
    load_plugin(app);
}

/// Loads `tauri-plugin-updater` when this build has a real key. Checks and installs have their
/// own switches; the plugin also holds the signature check of a kept installer.
fn load_plugin<R: Runtime>(app: &AppHandle<R>) {
    let section = app.config().plugins.0.get("updater");
    if !updater_configured(section) {
        tracing::info!("updater has no signing key; update checks are off in this build");
        return;
    }
    if !checks_in_this_build(section, cfg!(debug_assertions)) {
        tracing::info!("development build without a test feed: update checks are off");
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
    match app.plugin(builder.build()) {
        Ok(()) => REGISTERED.store(true, Ordering::SeqCst),
        Err(err) => tracing::warn!("updater plugin not loaded: {err}"),
    }
}

/// The check loop: about a minute after start, then whenever 24 h have passed.
pub fn start(app: AppHandle) {
    let _ = std::thread::Builder::new()
        .name("msd-update".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(45));
            loop {
                let due = UpdateState::load(&crate::setup::state_dir()).check_due(now_secs());
                if due && current_off_reason().is_none() {
                    run_check(&app, false);
                }
                std::thread::sleep(Duration::from_secs(3600));
            }
        });
}

/// The signed manifest refresh rides along with each check (same switch, same rules): never in
/// Offline mode, safe mode or with update checks switched off.
fn refresh_manifest() {
    let settings = crate::setup::current_settings();
    if !manifest_refresh_allowed(
        crate::setup::mode().safe_mode,
        settings.offline,
        settings.update_checks,
    ) {
        return;
    }
    crate::manifest_state::refresh();
}

pub fn manifest_refresh_allowed(safe_mode: bool, offline: bool, update_checks: bool) -> bool {
    !safe_mode && !offline && update_checks
}

/// One check now (the loop, or "Check now" with `by_hand`). Returns the status afterwards.
pub fn run_check(app: &AppHandle, by_hand: bool) -> UpdateStatus {
    refresh_manifest();
    if let Some(reason) = current_off_reason() {
        tracing::info!(reason, "update check skipped");
        return status();
    }
    if CHECKING.swap(true, Ordering::SeqCst) {
        return status();
    }
    set_status(app, |s| {
        s.state = "checking".into();
        s.error_kind = None;
    });
    let result = tauri::async_runtime::block_on(check_sources(app, by_hand));
    CHECKING.store(false, Ordering::SeqCst);
    match result {
        Ok(next) => set_status(app, |s| {
            s.state = next.to_string();
            if next != "ready" && next != "downloading" {
                s.progress = None;
            }
        }),
        Err(kind) => set_status(app, |s| {
            s.state = "error".into();
            s.error_kind = Some(kind.to_string());
        }),
    }
    status()
}

fn builder_for(app: &AppHandle, source: Source) -> Result<tauri_plugin_updater::Updater, String> {
    use tauri_plugin_updater::UpdaterExt;
    let endpoint = endpoint_for(app.config().plugins.0.get("updater"), source);
    let url = tauri::Url::parse(&endpoint).map_err(|e| e.to_string())?;
    let settings = crate::setup::current_settings();
    let mut builder = app
        .updater_builder()
        .endpoints(vec![url])
        .map_err(|e| e.to_string())?
        .timeout(Duration::from_secs(60))
        // Stop the pipe and the models only once the installer is written out and about to start.
        .on_before_exit(crate::setup::prepare_for_exit);
    builder = match settings.proxy_mode.as_str() {
        "none" => builder.no_proxy(),
        "manual" => match settings
            .proxy_url
            .as_deref()
            .and_then(|u| tauri::Url::parse(u).ok())
        {
            Some(proxy) => builder.proxy(proxy),
            None => builder,
        },
        _ => builder,
    };
    builder.build().map_err(|e| e.to_string())
}

/// Try the sources in order; returns the next state name or an error kind.
async fn check_sources(app: &AppHandle, by_hand: bool) -> Result<&'static str, &'static str> {
    let dir = crate::setup::state_dir();
    let now = now_secs();
    let mut state = UpdateState::load(&dir);
    state.last_check_at = Some(now);
    state.save(&dir);
    let bucket = rollout_bucket(&install_id(&dir));
    let blocked = version_blocked();
    let mut unreachable = false;
    for source in state.sources(now) {
        let updater = builder_for(app, source).map_err(|_| "other")?;
        let checked = updater.check().await;
        if source == Source::Primary {
            state.record_primary(checked.is_ok(), now);
            state.save(&dir);
        }
        let update = match checked {
            Ok(Some(update)) => update,
            Ok(None) => return Ok("up_to_date"),
            Err(err) => {
                tracing::info!(source = ?source, "update feed did not answer: {err}");
                unreachable |= !(refused_by_feed(&err) && nothing_published(app, source).await);
                continue;
            }
        };
        let pct = rollout_pct(&update.raw_json);
        match decide(source, bucket, pct, blocked) {
            Verdict::Take => {}
            Verdict::NotYet => return Ok("not_yet"),
            Verdict::FallbackOnlyWhenBlocked => return Ok("up_to_date"),
        }
        if !state.takes(&update.version, by_hand, blocked) {
            // The version left behind: what the feed offers may be another, older one.
            set_status(app, |s| s.version = state.held_back.clone());
            return Ok("held");
        }
        let auto = crate::manifest_state::effective_flags().auto_update;
        if !auto && !blocked {
            // The kill switch: nothing downloads by itself; "Check now" still shows the version.
            set_status(app, |s| s.version = Some(update.version.clone()));
            return Ok("not_yet");
        }
        return download(app, update).await;
    }
    no_release_outcome(unreachable)
}

/// The server answered, but not with a feed. The plugin says the same for a 404 and for a 503;
/// a failed connection it reports differently.
pub fn refused_by_feed(err: &tauri_plugin_updater::Error) -> bool {
    matches!(err, tauri_plugin_updater::Error::ReleaseNotFound)
}

/// Ask the feed once more for its status: nothing is there before the first release, while a
/// server in trouble, or a filter in between, answers something else and may hide an update.
async fn nothing_published(app: &AppHandle, source: Source) -> bool {
    let url = endpoint_for(app.config().plugins.0.get("updater"), source);
    let net = crate::commands::components::net_config();
    tauri::async_runtime::spawn_blocking(move || feed_status(&url, net))
        .await
        .ok()
        .flatten()
        .is_some_and(|status| matches!(status, 204 | 404 | 410))
}

/// HTTP status of `url`, or `None` when it cannot be reached.
fn feed_status(url: &str, mut net: msd_components::NetConfig) -> Option<u16> {
    // `endpoint_for` lets only a test feed on this PC through without https.
    net.allow_loopback_http = url.starts_with("http://");
    let client = msd_components::net::build_client(&net).ok()?;
    let reply = client.get(url).send().ok()?;
    Some(reply.status().as_u16())
}

/// What a check ends in when no feed offered a release: a feed that could not be reached is a
/// network problem; feeds that answered with nothing to offer mean there is no update.
pub fn no_release_outcome(unreachable: bool) -> Result<&'static str, &'static str> {
    if unreachable {
        Err("network")
    } else {
        Ok("up_to_date")
    }
}

async fn download(
    app: &AppHandle,
    update: tauri_plugin_updater::Update,
) -> Result<&'static str, &'static str> {
    let version = update.version.clone();
    let file_name = installer_file_name(&version).ok_or("other")?;
    let notes = update
        .raw_json
        .get("notes_url")
        .and_then(|v| v.as_str())
        .filter(|u| crate::commands::open_external::allowed_url(u).is_ok())
        .map(str::to_string);
    set_status(app, |s| {
        s.state = "downloading".into();
        s.version = Some(version.clone());
        s.notes_url = notes.clone();
        s.progress = Some(0);
    });
    let _busy = crate::headless::begin("update_download");
    let progress_app = app.clone();
    let mut received: u64 = 0;
    let mut last_pct = 0u8;
    let bytes = update
        .download(
            |chunk, total| {
                received += chunk as u64;
                if let Some(total) = total.filter(|t| *t > 0) {
                    let pct = ((received * 100) / total).min(100) as u8;
                    if pct >= last_pct + 5 {
                        last_pct = pct;
                        set_status(&progress_app, |s| s.progress = Some(pct));
                    }
                }
            },
            || {},
        )
        .await
        .map_err(|err| {
            tracing::warn!(version, "update download not used: {err}");
            download_error_kind(&err)
        })?;
    let dir = updates_dir();
    std::fs::create_dir_all(&dir).map_err(|_| "disk")?;
    let path = dir.join(&file_name);
    std::fs::write(&path, &bytes).map_err(|_| "disk")?;
    let state_dir = crate::setup::state_dir();
    let mut state = UpdateState::load(&state_dir);
    state.keep_installer(
        &dir,
        CachedInstaller {
            version: version.clone(),
            file: file_name,
            sha256: sha256_hex(&bytes),
            raw_json: Some(update.raw_json.clone()),
        },
    );
    state.pending_raw_json = Some(update.raw_json.clone());
    state.held_back = None;
    state.save(&state_dir);
    if let Ok(mut slot) = PENDING.lock() {
        *slot = Some(Pending { update, file: path });
    }
    set_status(app, |s| s.progress = Some(100));
    tracing::info!(
        version,
        "update downloaded; it installs when the app closes"
    );
    Ok("ready")
}

/// The error kind of a failed download. Every signature problem is `signature`, including a
/// signature that does not name the announced version (`requireSignedVersion`): that is a
/// tampered or wrongly signed release, never a network problem.
pub fn download_error_kind(err: &tauri_plugin_updater::Error) -> &'static str {
    use tauri_plugin_updater::Error;
    match err {
        Error::Minisign(_)
        | Error::SignatureUtf8(_)
        | Error::Base64(_)
        | Error::MissingSignedVersion
        | Error::SignedVersionMismatch { .. } => "signature",
        _ => "network",
    }
}

/// A kept older installer still matches the updater signature it was downloaded with (checked
/// again right before "Reinstall previous version" runs it; the hash in update.json alone is
/// not proof).
pub fn verify_kept_installer(
    app: &AppHandle,
    installer: &CachedInstaller,
    bytes: &[u8],
) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    // Safe mode starts without the updater, and it is where a broken version is left behind.
    if !REGISTERED.load(Ordering::SeqCst) {
        load_plugin(app);
    }
    if !REGISTERED.load(Ordering::SeqCst) {
        return Err("the updater is off in this build".into());
    }
    let raw = installer
        .raw_json
        .clone()
        .ok_or_else(|| "no signature was kept for it".to_string())?;
    // An older version is never "an update": take the release as it is for this check.
    let update = app
        .updater_builder()
        .version_comparator(|_, _| true)
        .build()
        .map_err(|e| e.to_string())?
        .restore_update(raw)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "no release for this PC".to_string())?;
    if update.version != installer.version {
        return Err("the kept release is for another version".into());
    }
    update.verify(bytes).map_err(|e| e.to_string())
}

/// An update is downloaded and may install now (not in safe mode, not headless, nothing busy).
pub fn ready_to_install() -> bool {
    let mode = crate::setup::mode();
    !mode.safe_mode
        && !mode.headless
        && !INSTALLING.load(Ordering::SeqCst)
        && PENDING.lock().is_ok_and(|p| p.is_some())
        && install_blocker(&crate::headless::running_kinds()).is_none()
}

/// "Install now" (restart afterwards) or install-on-close (no restart). On success the
/// installer runs and this process exits; on failure the error kind comes back.
pub fn install(app: &AppHandle, restart: bool) -> Result<(), String> {
    if crate::setup::mode().safe_mode {
        return Err("safe_mode".into());
    }
    if let Some(waits) = install_blocker(&crate::headless::running_kinds()) {
        return Err(waits.to_string());
    }
    let pending = PENDING
        .lock()
        .map_err(|_| "other".to_string())?
        .take()
        .ok_or_else(|| "nothing".to_string())?;
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("installing".into());
    }
    let bytes = match std::fs::read(&pending.file) {
        Ok(bytes) => bytes,
        Err(_) => {
            INSTALLING.store(false, Ordering::SeqCst);
            return Err("disk".into());
        }
    };
    // Check the signature before anything stops (R1-W3-03): a bad file never stops the pipe.
    if let Err(err) = pending.update.verify(&bytes) {
        tracing::warn!("downloaded update not used: {err}");
        INSTALLING.store(false, Ordering::SeqCst);
        set_status(app, |s| {
            s.state = "error".into();
            s.error_kind = Some("signature".into());
        });
        return Err("signature".into());
    }
    set_status(app, |s| s.state = "installing".into());
    if let Err(err) = snapshot_catalog(crate::setup::data_root(), &current_version()) {
        tracing::warn!("catalog copy before the update failed: {err}");
        INSTALLING.store(false, Ordering::SeqCst);
        if let Ok(mut slot) = PENDING.lock() {
            *slot = Some(pending);
        }
        set_status(app, |s| {
            s.state = "ready".into();
            s.error_kind = Some("disk".into());
        });
        return Err("disk".into());
    }
    let update = pending.update.clone().restart_after_install(restart);
    // Verifies the signature again, writes the installer out, runs the on_before_exit hook
    // (setup::prepare_for_exit, set in `builder_for`) right before it starts the installer, and
    // exits this process. Anything that fails before the hook leaves the app as it was.
    let result = update.install(&bytes);
    INSTALLING.store(false, Ordering::SeqCst);
    let message = result.err().map(|e| e.to_string()).unwrap_or_default();
    tracing::warn!("update install did not start: {message}");
    Err(after_failed_install(app, restart, pending))
}

/// The installer did not start. Before the handover nothing stopped: the update stays ready. After
/// it (the pipe, the models and logging are off), "Install now" restarts the app, which offers
/// the same update again; install-on-close lets the app finish closing.
fn after_failed_install(app: &AppHandle, restart: bool, pending: Pending) -> String {
    let handed_over = crate::setup::handed_over();
    crate::setup::clear_handover_marker(crate::setup::data_root());
    if handed_over {
        if restart {
            app.restart();
        }
        return "other".into();
    }
    if let Ok(mut slot) = PENDING.lock() {
        *slot = Some(pending);
    }
    set_status(app, |s| {
        s.state = "ready".into();
        s.error_kind = Some("other".into());
    });
    "other".into()
}

/// After a restart: the update downloaded last time is offered again (verified on install).
pub fn restore_pending(app: &AppHandle) {
    if !REGISTERED.load(Ordering::SeqCst) {
        return;
    }
    use tauri_plugin_updater::UpdaterExt;
    let state = UpdateState::load(&crate::setup::state_dir());
    if let Some(held) = state
        .held_back
        .clone()
        .filter(|held| version_order(held, &current_version()).is_gt())
    {
        set_status(app, |s| {
            s.state = "held".into();
            s.version = Some(held);
        });
    }
    let Some(raw) = state.pending_raw_json.clone() else {
        return;
    };
    let Ok(updater) = app
        .updater_builder()
        .on_before_exit(crate::setup::prepare_for_exit)
        .build()
    else {
        return;
    };
    let Ok(Some(update)) = updater.restore_update(raw) else {
        return;
    };
    let Some(file) = installer_file_name(&update.version).map(|n| updates_dir().join(n)) else {
        return;
    };
    if !file.is_file() {
        return;
    }
    let version = update.version.clone();
    if let Ok(mut slot) = PENDING.lock() {
        *slot = Some(Pending { update, file });
    }
    set_status(app, |s| {
        s.state = "ready".into();
        s.version = Some(version);
        s.progress = Some(100);
    });
}

/// Whether "Install now"/close may install, and what blocks it.
pub fn install_flags_for_close() -> bool {
    ready_to_install() && crate::manifest_state::effective_flags().auto_update
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("MSD_TEST_SCRATCH")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join(format!(
            "msd-update-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn version_only_user_agent() {
        assert_eq!(user_agent("0.1.0"), "MuteScrollDesktop/0.1.0");
    }

    #[test]
    fn safe_mode_offline_mode_and_the_switch_keep_the_manifest_refresh_off() {
        assert!(manifest_refresh_allowed(false, false, true));
        assert!(!manifest_refresh_allowed(true, false, true), "safe mode");
        assert!(!manifest_refresh_allowed(false, true, true), "offline");
        assert!(
            !manifest_refresh_allowed(false, false, false),
            "switched off"
        );
    }

    #[test]
    fn safe_and_offline_modes_keep_checks_off() {
        assert_eq!(off_reason(true, false), Some("safe_mode"));
        assert_eq!(off_reason(false, true), Some("offline"));
        assert_eq!(off_reason(false, false), None);
    }

    #[test]
    fn the_shipping_key_turns_the_updater_on_and_placeholders_keep_it_off() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let shipping = conf["plugins"].get("updater");
        assert!(updater_configured(shipping), "the operator's key (D16)");
        // A release build checks the public feeds, a development build does not.
        assert!(checks_in_this_build(shipping, false));
        assert!(!checks_in_this_build(shipping, true));
        assert!(!updater_configured(None));
        let pending = json!({
            "pubkey": "MINISIGN_PUBLIC_KEY_PENDING_AND_LONG_ENOUGH_TO_COUNT",
            "endpoints": [PRIMARY_ENDPOINT]
        });
        assert!(!updater_configured(Some(&pending)));
        // The two feeds in the config are the primary and the GitHub fallback, in that order.
        assert_eq!(
            conf["plugins"]["updater"]["endpoints"],
            json!([PRIMARY_ENDPOINT, FALLBACK_ENDPOINT])
        );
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
        // A loopback test feed counts only in a debug build (a release build stays https-only).
        let loopback = json!({
            "pubkey": real["pubkey"],
            "endpoints": ["http://127.0.0.1:8765/latest.json"]
        });
        assert_eq!(updater_configured(Some(&loopback)), cfg!(debug_assertions));
        assert!(checks_in_this_build(Some(&loopback), true));
        assert!(!endpoint_allowed("http://192.168.1.5:8765/latest.json"));
    }

    #[test]
    fn a_feed_with_nothing_published_is_no_update_not_a_network_error() {
        use tauri_plugin_updater::Error;
        assert!(refused_by_feed(&Error::ReleaseNotFound));
        assert!(!refused_by_feed(&Error::Network("timed out".into())));
        assert_eq!(no_release_outcome(false), Ok("up_to_date"));
        assert_eq!(no_release_outcome(true), Err("network"));
    }

    #[test]
    fn a_server_in_trouble_is_told_apart_from_nothing_published() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/latest.json", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for status in ["404 Not Found", "503 Service Unavailable"] {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0u8; 1024]);
                let reply =
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        let ask = || {
            let url = url.clone();
            let net = msd_components::NetConfig {
                proxy: msd_components::ProxySetting::Off,
                ..Default::default()
            };
            // The way the check asks: from a blocking thread of the async runtime.
            tauri::async_runtime::block_on(tauri::async_runtime::spawn_blocking(move || {
                feed_status(&url, net)
            }))
            .unwrap()
        };
        assert_eq!(ask(), Some(404));
        assert_eq!(ask(), Some(503));
        server.join().unwrap();
        assert_eq!(ask(), None, "nobody answers any more");
    }

    #[test]
    fn every_signature_problem_is_a_signature_error() {
        use tauri_plugin_updater::Error;
        assert_eq!(
            download_error_kind(&Error::MissingSignedVersion),
            "signature"
        );
        assert_eq!(
            download_error_kind(&Error::SignedVersionMismatch {
                signed: "1.0.0".into(),
                announced: "9.9.9".into()
            }),
            "signature"
        );
        assert_eq!(
            download_error_kind(&Error::SignatureUtf8("x".into())),
            "signature"
        );
        assert_eq!(download_error_kind(&Error::Network("x".into())), "network");
        assert!(
            UPDATE_ERROR_KINDS.contains(&"signature") && UPDATE_ERROR_KINDS.contains(&"network")
        );
    }

    #[test]
    fn the_feeds_come_from_the_config_in_order() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let section = conf["plugins"].get("updater");
        assert_eq!(endpoint_for(section, Source::Primary), PRIMARY_ENDPOINT);
        assert_eq!(endpoint_for(section, Source::Fallback), FALLBACK_ENDPOINT);
        assert_eq!(endpoint_for(None, Source::Primary), PRIMARY_ENDPOINT);
        let one = json!({ "endpoints": ["https://mutescroll.xyz/desktop/beta.json"] });
        assert_eq!(
            endpoint_for(Some(&one), Source::Primary),
            "https://mutescroll.xyz/desktop/beta.json"
        );
        assert_eq!(
            endpoint_for(Some(&one), Source::Fallback),
            FALLBACK_ENDPOINT
        );
        let odd = json!({ "endpoints": ["ftp://mutescroll.xyz/latest.json"] });
        assert_eq!(endpoint_for(Some(&odd), Source::Primary), PRIMARY_ENDPOINT);
    }

    #[test]
    fn the_install_id_is_random_local_and_stable() {
        let dir = scratch("id");
        let first = install_id(&dir);
        assert_eq!(first.len(), 32);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(install_id(&dir), first, "kept across starts");
        let other = scratch("id2");
        assert_ne!(install_id(&other), first, "random per install");
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(other);
    }

    #[test]
    fn rollout_buckets_follow_the_plan_formula_and_spread() {
        // sha256("a")[0] = 0xca = 202 → 202 % 100 = 2.
        assert_eq!(rollout_bucket("a"), 2);
        let mut seen = [0u32; 100];
        for i in 0..5000 {
            seen[rollout_bucket(&format!("install-{i}")) as usize] += 1;
        }
        assert!(seen.iter().all(|n| *n > 0), "every bucket is used");
        // About 10% of installs take a 10% rollout.
        let ten: u32 = seen[..10].iter().sum();
        assert!((350..=650).contains(&ten), "{ten}");
        assert_eq!(rollout_pct(&json!({ "rollout_pct": 10 })), 10);
        assert_eq!(rollout_pct(&json!({ "rollout_pct": 250 })), 100);
        assert_eq!(rollout_pct(&json!({ "rollout_pct": 49.9 })), 49);
        assert_eq!(rollout_pct(&json!({})), 0);
        assert_eq!(rollout_pct(&json!({ "rollout_pct": "50" })), 0);
    }

    #[test]
    fn the_rollout_rule_and_the_fallback_rule() {
        assert_eq!(decide(Source::Primary, 9, 10, false), Verdict::Take);
        assert_eq!(decide(Source::Primary, 10, 10, false), Verdict::NotYet);
        assert_eq!(decide(Source::Primary, 99, 100, false), Verdict::Take);
        assert_eq!(decide(Source::Primary, 0, 0, false), Verdict::NotYet);
        // The GitHub copy (always rollout 0) only ever helps a blocked version.
        assert_eq!(
            decide(Source::Fallback, 0, 100, false),
            Verdict::FallbackOnlyWhenBlocked
        );
        assert_eq!(decide(Source::Fallback, 50, 0, true), Verdict::Take);
        // A blocked version takes the update whatever its bucket.
        assert_eq!(decide(Source::Primary, 99, 0, true), Verdict::Take);
    }

    #[test]
    fn the_github_copy_is_read_only_after_seven_days_without_the_primary() {
        let day = 24 * 3600;
        let mut state = UpdateState::default();
        let t0 = 1_800_000_000;
        assert_eq!(state.sources(t0), vec![Source::Primary]);
        state.record_primary(false, t0);
        assert_eq!(state.sources(t0 + 6 * day), vec![Source::Primary]);
        assert_eq!(
            state.sources(t0 + 7 * day + 1),
            vec![Source::Primary, Source::Fallback]
        );
        // A later failure does not move the start of the outage.
        state.record_primary(false, t0 + 3 * day);
        assert_eq!(state.primary_failing_since, Some(t0));
        state.record_primary(true, t0 + 8 * day);
        assert_eq!(state.sources(t0 + 9 * day), vec![Source::Primary]);
        assert_eq!(state.last_primary_ok_at, Some(t0 + 8 * day));
    }

    #[test]
    fn checks_run_at_start_and_every_24_hours() {
        let mut state = UpdateState::default();
        assert!(state.check_due(1000));
        state.last_check_at = Some(1000);
        assert!(!state.check_due(1000 + CHECK_EVERY_SECS - 1));
        assert!(state.check_due(1000 + CHECK_EVERY_SECS));
        // A clock set back does not stop checks.
        assert!(state.check_due(10));
    }

    #[test]
    fn a_version_the_person_stepped_back_from_does_not_come_back_by_itself() {
        let dir = scratch("held-back");
        // 0.3.0 had 0.3.0's own download remembered when "Reinstall previous version" ran.
        let mut state = UpdateState {
            pending_raw_json: Some(json!({ "version": "0.3.0" })),
            ..UpdateState::default()
        };
        state.hold_back("0.3.0");
        assert!(
            state.pending_raw_json.is_none(),
            "nothing installs on close"
        );
        // The older version reads the same file after its installer ran.
        state.save(&dir);
        let state = UpdateState::load(&dir);
        assert!(!state.takes("0.3.0", false, false), "the daily check");
        assert!(!state.takes("0.2.9", false, false), "nor anything older");
        assert!(state.takes("0.3.1", false, false), "a newer version comes");
        assert!(state.takes("0.3.0", true, false), "Check now asks for it");
        assert!(
            state.takes("0.3.0", false, true),
            "the version in use has a known problem"
        );
        // A second step back, from 0.2.0: the newest version left stays away too.
        let mut state = state;
        state.hold_back("0.2.0");
        assert!(!state.takes("0.3.0", false, false), "left first");
        assert!(state.takes("0.3.1", false, false));
        state.hold_back("0.10.0");
        assert!(!state.takes("0.9.0", false, false), "versions, not text");
        // Without a step back every offer is taken, also with an update.json written before.
        std::fs::write(dir.join(STATE_FILE), r#"{"last_check_at":5}"#).unwrap();
        assert!(UpdateState::load(&dir).takes("0.3.0", false, false));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn installs_wait_for_answers_imports_and_downloads() {
        assert_eq!(install_blocker(&[]), None);
        assert_eq!(install_blocker(&["mcp_client", "embedding"]), None);
        assert_eq!(install_blocker(&["download", "answer"]), Some("answer"));
        assert_eq!(install_blocker(&["summary"]), Some("answer"));
        assert_eq!(install_blocker(&["import"]), Some("import"));
        assert_eq!(install_blocker(&["download"]), Some("download"));
        // The update's own download does not block its install.
        assert_eq!(install_blocker(&["update_download"]), None);
    }

    #[test]
    fn three_installers_are_kept_and_the_previous_one_is_found_by_hash() {
        let dir = scratch("installers");
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = UpdateState::default();
        for (version, body) in [
            ("0.1.0", "zero-one"),
            ("0.1.1", "zero-one-one"),
            ("0.2.0", "zero-two"),
            ("0.3.0", "zero-three"),
        ] {
            let file = installer_file_name(version).unwrap();
            std::fs::write(dir.join(&file), body).unwrap();
            state.keep_installer(
                &dir,
                CachedInstaller {
                    version: version.into(),
                    file,
                    sha256: sha256_hex(body.as_bytes()),
                    raw_json: None,
                },
            );
        }
        let versions: Vec<&str> = state
            .installers
            .iter()
            .map(|i| i.version.as_str())
            .collect();
        assert_eq!(versions, vec!["0.1.1", "0.2.0", "0.3.0"]);
        assert!(!dir.join(installer_file_name("0.1.0").unwrap()).exists());
        let previous = state.previous_installer(&dir, "0.3.0").unwrap();
        assert_eq!(previous.version, "0.2.0");
        // A changed file is never offered.
        std::fs::write(dir.join(&previous.file), "tampered").unwrap();
        assert_eq!(
            state.previous_installer(&dir, "0.3.0").unwrap().version,
            "0.1.1"
        );
        assert!(state.previous_installer(&dir, "0.1.1").is_none());
        // Round trip through update.json.
        state.save(&dir);
        assert_eq!(UpdateState::load(&dir), state);
        assert_eq!(installer_file_name("../evil"), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn installer_entries_with_another_file_name_are_dropped_never_deleted_or_run() {
        let dir = scratch("installer-names");
        let updates = dir.join("updates");
        std::fs::create_dir_all(&updates).unwrap();
        // A file outside updates\ that an edited update.json points at.
        let victim = dir.join("thesis.docx");
        std::fs::write(&victim, "keep me").unwrap();
        let entry = |version: &str, file: String, body: &str| CachedInstaller {
            version: version.into(),
            file,
            sha256: sha256_hex(body.as_bytes()),
            raw_json: None,
        };
        let edited = UpdateState {
            installers: vec![
                entry("0.0.9", victim.display().to_string(), "keep me"),
                entry("0.1.0", r"..\..\thesis.docx".into(), "keep me"),
                entry("0.1.1", installer_file_name("0.1.1").unwrap(), "one-one"),
            ],
            ..UpdateState::default()
        };
        std::fs::write(
            updates.join(installer_file_name("0.1.1").unwrap()),
            "one-one",
        )
        .unwrap();
        let state_dir = dir.join("state");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::write(
            state_dir.join(STATE_FILE),
            serde_json::to_vec(&edited).unwrap(),
        )
        .unwrap();
        let mut state = UpdateState::load(&state_dir);
        let versions: Vec<&str> = state
            .installers
            .iter()
            .map(|i| i.version.as_str())
            .collect();
        assert_eq!(
            versions,
            vec!["0.1.1"],
            "only the entry named the app's way stays"
        );
        // Even entries that skip load() are never used for a delete or a run.
        state.installers.insert(0, edited.installers[0].clone());
        assert_eq!(
            state.previous_installer(&updates, "0.2.0").unwrap().version,
            "0.1.1"
        );
        for (version, body) in [("0.2.0", "two"), ("0.3.0", "three"), ("0.4.0", "four")] {
            let file = installer_file_name(version).unwrap();
            std::fs::write(updates.join(&file), body).unwrap();
            state.keep_installer(&updates, entry(version, file, body));
        }
        state.keep_installer(&updates, entry("0.5.0", victim.display().to_string(), "x"));
        assert!(
            victim.is_file(),
            "a file outside updates\\ is never deleted"
        );
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        assert!(state.installers.iter().all(CachedInstaller::named_right));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_catalog_is_copied_online_before_an_update() {
        let root = scratch("snapshot");
        std::fs::create_dir_all(&root).unwrap();
        {
            let store = msd_index::CatalogStore::open(msd_types::paths::catalog_db(&root)).unwrap();
            store.set_setting("theme", "dark").unwrap();
            // The live connection stays open while the copy is made.
            let first = snapshot_catalog(&root, "0.1.0").unwrap();
            assert!(first.is_file());
            let copy = msd_index::CatalogStore::open(&first).unwrap();
            assert_eq!(copy.setting("theme").unwrap().as_deref(), Some("dark"));
        }
        snapshot_catalog(&root, "0.2.0").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        snapshot_catalog(&root, "0.3.0").unwrap();
        assert!(snapshot_for(&root, "0.3.0").is_some());
        assert!(snapshot_for(&root, "0.2.0").is_some());
        assert!(
            snapshot_for(&root, "0.1.0").is_none(),
            "two copies are kept"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
