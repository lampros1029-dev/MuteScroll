//! Resumable, verified downloads (plan 7.6) and the per-row state machine the Components panel shows.
//!
//! A download writes `<id>.part` plus `<id>.part.json` (url, validator, size, sha256). Resume sends
//! `Range: bytes=N-` with `If-Range` (strong ETag or Last-Modified from the same URL): 206 appends,
//! 200 restarts. Existing part bytes are re-hashed on resume, then hashing streams with the
//! transfer. The part becomes the final file through an atomic same-volume rename only after the
//! size and SHA-256 match; on a mismatch the part is deleted and the next mirror is tried.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, ETAG, IF_RANGE, LAST_MODIFIED, RANGE};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::disk;
use crate::net::NetConfig;
use crate::verify::{self, to_hex};

// ---------------------------------------------------------------------------------------------
// Row state machine (what the UI shows per component).
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadState {
    Queued,
    Downloading,
    Verifying,
    Ready,
    Paused,
    WaitingForInternet,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadJob {
    pub id: String,
    pub state: DownloadState,
    pub received: u64,
    pub total: u64,
    pub error: Option<String>,
}

impl DownloadJob {
    pub fn queued(id: impl Into<String>, total: u64) -> Self {
        Self {
            id: id.into(),
            state: DownloadState::Queued,
            received: 0,
            total,
            error: None,
        }
    }

    pub fn start(&mut self) {
        if matches!(
            self.state,
            DownloadState::Queued
                | DownloadState::Paused
                | DownloadState::WaitingForInternet
                | DownloadState::Failed
        ) {
            self.state = DownloadState::Downloading;
            self.error = None;
        }
    }

    pub fn pause(&mut self) {
        if matches!(
            self.state,
            DownloadState::Downloading | DownloadState::Queued | DownloadState::WaitingForInternet
        ) {
            self.state = DownloadState::Paused;
        }
    }

    pub fn resume(&mut self) {
        if self.state == DownloadState::Paused {
            self.state = DownloadState::Downloading;
        }
    }

    pub fn cancel(&mut self) {
        if !matches!(self.state, DownloadState::Ready) {
            self.state = DownloadState::Queued;
            self.received = 0;
            self.error = None;
        }
    }

    pub fn wait_for_internet(&mut self) {
        if self.state == DownloadState::Downloading {
            self.state = DownloadState::WaitingForInternet;
        }
    }

    pub fn add_bytes(&mut self, count: u64) {
        if self.state != DownloadState::Downloading {
            return;
        }
        self.received = self.received.saturating_add(count).min(self.total);
        if self.total > 0 && self.received >= self.total {
            self.state = DownloadState::Verifying;
        }
    }

    pub fn finish_verify(&mut self, hash_ok: bool) {
        if self.state != DownloadState::Verifying {
            return;
        }
        if hash_ok {
            self.state = DownloadState::Ready;
            self.error = None;
        } else {
            self.state = DownloadState::Failed;
            self.error = Some("The downloaded file did not match the pinned hash.".into());
        }
    }

    pub fn fail(&mut self, message: impl Into<String>) {
        self.state = DownloadState::Failed;
        self.error = Some(message.into());
    }

    pub fn progress_pct(&self) -> Option<u8> {
        if self.total == 0 {
            return None;
        }
        Some(((self.received.saturating_mul(100)) / self.total).min(100) as u8)
    }
}

pub fn state_label(state: DownloadState) -> &'static str {
    match state {
        DownloadState::Queued => "Queued",
        DownloadState::Downloading => "Downloading",
        DownloadState::Verifying => "Verifying",
        DownloadState::Ready => "Ready",
        DownloadState::Paused => "Paused",
        DownloadState::WaitingForInternet => "Waiting for internet",
        DownloadState::Failed => "Failed",
    }
}

/// The lowercase status key sent over IPC.
pub fn state_key(state: DownloadState) -> &'static str {
    match state {
        DownloadState::Queued => "queued",
        DownloadState::Downloading => "downloading",
        DownloadState::Verifying => "verifying",
        DownloadState::Ready => "ready",
        DownloadState::Paused => "paused",
        DownloadState::WaitingForInternet => "waiting",
        DownloadState::Failed => "failed",
    }
}

// ---------------------------------------------------------------------------------------------
// Downloader.
// ---------------------------------------------------------------------------------------------

/// Pause and cancel switches shared between the UI thread and the download thread.
#[derive(Debug, Default)]
pub struct Control {
    paused: AtomicBool,
    cancelled: AtomicBool,
}

impl Control {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }
    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
    fn keep_going(&self) -> bool {
        !self.is_paused() && !self.is_cancelled()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Connecting,
    /// Re-hashing bytes already on disk before a resume (about 3 s per GB).
    Rehashing,
    Downloading,
    Verifying,
    Done,
}

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub phase: Phase,
    pub received: u64,
    pub total: u64,
    /// Measured over the last few seconds of transfer.
    pub speed_bps: Option<u64>,
    /// Shown only after 5 s of measured throughput (plan 6.7).
    pub eta_secs: Option<u64>,
    /// Which URL (0 = primary) is serving the bytes.
    pub url_index: usize,
}

/// Part of a per-source reason when the bytes did not hash to the pinned value.
pub const HASH_MISMATCH: &str = "the file did not match the pinned hash";

/// A row that waits because the connection is metered (plan 7.6): it starts once the person
/// allows it (`Manager::allow_metered`) or the PC is on an unmetered network.
pub const METERED_WAIT: &str =
    "This connection is metered, so the download waits. Allow it, or it starts on an unmetered network.";

/// A component the signed manifest blocks (plan 7.5, [`crate::remote`]): it is not downloaded and
/// not used. The next app version pins a fixed one.
pub const BLOCKED: &str =
    "This version has a known problem, so MuteScroll Desktop does not use it. The next app update brings a fixed one.";

/// Kind of an error message this crate wrote into a row (see [`DownloadError::kind`]), for
/// messages that are stored as text (`DownloadJob::error`).
pub fn error_kind_of(message: &str) -> &'static str {
    if message == DownloadError::Offline.user_message() {
        "offline"
    } else if message == METERED_WAIT {
        "metered"
    } else if message == BLOCKED {
        "blocked"
    } else if message.starts_with("Not enough free space") {
        "disk_full"
    } else if message.contains(HASH_MISMATCH) || message.contains("did not match the pinned hash") {
        "hash_mismatch"
    } else if message.contains("in the app folder are damaged") {
        "installed_damaged"
    } else if message.starts_with("Download failed") {
        if message.contains("network:") {
            "network"
        } else {
            "source_failed"
        }
    } else if message.starts_with("Could not save the file")
        || message.starts_with("Could not unpack")
    {
        "io"
    } else {
        "other"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    /// Offline mode is on.
    Offline,
    /// Paused by the user; the part file and its metadata are kept.
    Paused,
    /// Cancelled by the user; the part file is deleted.
    Cancelled,
    /// Not enough room. The part file is kept.
    DiskFull {
        needed: u64,
        free: u64,
    },
    /// Every URL failed. One plain reason per URL, in order.
    AllSourcesFailed(Vec<String>),
    Io(String),
    /// The connection became metered during the download; the part file is kept and the row
    /// waits ([`METERED_WAIT`]).
    Metered,
}

impl DownloadError {
    pub fn user_message(&self) -> String {
        match self {
            DownloadError::Offline => "Offline mode is on.".into(),
            DownloadError::Paused => "Paused.".into(),
            DownloadError::Cancelled => "Cancelled.".into(),
            DownloadError::DiskFull { needed, free } => format!(
                "Not enough free space: {} needed, {} free.",
                disk::human_size(*needed),
                disk::human_size(*free)
            ),
            DownloadError::AllSourcesFailed(reasons) => match reasons.last() {
                Some(last) => format!("Download failed: {last}"),
                None => "Download failed.".into(),
            },
            DownloadError::Io(msg) => format!("Could not save the file: {msg}"),
            DownloadError::Metered => METERED_WAIT.into(),
        }
    }

    /// Stable kind of this error for the UI (which shows its own English or Greek text).
    pub fn kind(&self) -> &'static str {
        match self {
            DownloadError::Offline => "offline",
            DownloadError::Paused | DownloadError::Cancelled => "other",
            DownloadError::DiskFull { .. } => "disk_full",
            DownloadError::AllSourcesFailed(_) if self.is_network() => "network",
            DownloadError::AllSourcesFailed(reasons)
                if reasons.iter().any(|r| r.contains(HASH_MISMATCH)) =>
            {
                "hash_mismatch"
            }
            DownloadError::AllSourcesFailed(_) => "source_failed",
            DownloadError::Io(_) => "io",
            DownloadError::Metered => "metered",
        }
    }

    /// Network trouble the user can fix by reconnecting (shown as "Waiting for internet").
    pub fn is_network(&self) -> bool {
        matches!(self, DownloadError::AllSourcesFailed(reasons)
            if !reasons.is_empty() && reasons.iter().all(|r| r.starts_with("network:")))
    }
}

/// What to fetch and where to put it.
#[derive(Debug, Clone)]
pub struct Target {
    pub id: String,
    pub urls: Vec<String>,
    pub size: u64,
    pub sha256: String,
    pub dest: PathBuf,
    pub part: PathBuf,
}

impl Target {
    pub fn meta_path(&self) -> PathBuf {
        let mut name = self.part.as_os_str().to_owned();
        name.push(".json");
        PathBuf::from(name)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PartMeta {
    pub url: String,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    pub size: u64,
    pub sha256: String,
}

impl PartMeta {
    /// `If-Range` needs a strong validator (RFC 9110 13.1.5); weak ETags are never sent.
    fn validator(&self) -> Option<String> {
        match &self.etag {
            Some(tag) if !tag.starts_with("W/") => Some(tag.clone()),
            _ => self.last_modified.clone(),
        }
    }
}

pub fn read_meta(path: &Path) -> Option<PartMeta> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_meta(path: &Path, meta: &PartMeta) -> Result<(), DownloadError> {
    let text = serde_json::to_string_pretty(meta).map_err(|e| DownloadError::Io(e.to_string()))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(|e| DownloadError::Io(e.to_string()))?;
    rename_with_retry(&tmp, path).map_err(|e| DownloadError::Io(e.to_string()))
}

fn remove_part(target: &Target) {
    let _ = fs::remove_file(&target.part);
    let _ = fs::remove_file(target.meta_path());
}

/// Throughput meter: speed over a sliding window, ETA after 5 s of transfer.
struct Meter {
    started: Instant,
    samples: Vec<(Instant, u64)>,
    window: Duration,
}

impl Meter {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            samples: Vec::new(),
            window: Duration::from_secs(5),
        }
    }

    fn record(&mut self, received: u64) {
        let now = Instant::now();
        self.samples.push((now, received));
        let window = self.window;
        self.samples
            .retain(|(t, _)| now.duration_since(*t) <= window + Duration::from_millis(500));
    }

    fn speed(&self) -> Option<u64> {
        let (first, last) = (self.samples.first()?, self.samples.last()?);
        let secs = last.0.duration_since(first.0).as_secs_f64();
        if secs < 0.25 {
            return None;
        }
        Some(((last.1.saturating_sub(first.1)) as f64 / secs) as u64)
    }

    fn eta(&self, received: u64, total: u64) -> Option<u64> {
        if self.started.elapsed() < Duration::from_secs(5) {
            return None;
        }
        let speed = self.speed()?;
        if speed == 0 {
            return None;
        }
        Some(total.saturating_sub(received) / speed)
    }
}

struct Reporter<'a> {
    on_progress: &'a mut dyn FnMut(&Progress),
    last: Option<Instant>,
    meter: Meter,
    total: u64,
}

impl Reporter<'_> {
    fn report(&mut self, phase: Phase, received: u64, url_index: usize, force: bool) {
        if phase == Phase::Downloading {
            self.meter.record(received);
        }
        let due = self
            .last
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(200));
        if !(force || due) {
            return;
        }
        self.last = Some(Instant::now());
        let (speed_bps, eta_secs) = if phase == Phase::Downloading {
            (self.meter.speed(), self.meter.eta(received, self.total))
        } else {
            (None, None)
        };
        (self.on_progress)(&Progress {
            phase,
            received,
            total: self.total,
            speed_bps,
            eta_secs,
            url_index,
        });
    }
}

enum Attempt {
    Complete,
    /// Try the same URL again (dropped connection, 5xx, 429, timeout).
    Retry(String),
    /// Give up on this URL (404, refused redirect, wrong size).
    NextUrl(String),
}

/// Download `target` and verify it. Blocking; run it on its own thread.
pub fn fetch(
    client: &reqwest::blocking::Client,
    cfg: &NetConfig,
    target: &Target,
    control: &Control,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<(), DownloadError> {
    if cfg.offline {
        return Err(DownloadError::Offline);
    }
    let mut rep = Reporter {
        on_progress,
        last: None,
        meter: Meter::new(),
        total: target.size,
    };
    for dir in [target.part.parent(), target.dest.parent()]
        .into_iter()
        .flatten()
    {
        fs::create_dir_all(dir).map_err(|e| DownloadError::Io(e.to_string()))?;
    }

    // Already there and intact (for example after a restart that lost its state).
    if file_len(&target.dest) == Some(target.size) {
        rep.report(Phase::Verifying, target.size, 0, true);
        if verify::file_matches(&target.dest, &target.sha256).unwrap_or(false) {
            remove_part(target);
            rep.report(Phase::Done, target.size, 0, true);
            return Ok(());
        }
        let _ = fs::remove_file(&target.dest);
    }

    let meta_path = target.meta_path();
    let fresh = PartMeta {
        size: target.size,
        sha256: target.sha256.clone(),
        ..PartMeta::default()
    };
    let mut meta = match read_meta(&meta_path) {
        Some(m) if m.sha256 == target.sha256 && m.size == target.size => m,
        // The part belongs to another version of the file.
        Some(_) => {
            remove_part(target);
            fresh
        }
        // No metadata: keep the bytes (the final hash decides) but send no If-Range.
        None => fresh,
    };
    let mut have = file_len(&target.part).unwrap_or(0);
    if have > target.size {
        remove_part(target);
        have = 0;
    }

    // Free-space preflight (GetDiskFreeSpaceExW >= what is left + reserve).
    let needed = match cfg.reserve_bytes {
        Some(reserve) => target.size.saturating_sub(have).saturating_add(reserve),
        None => disk::required_free(target.size, have),
    };
    if let Some(free) = target.part.parent().and_then(disk::free_bytes) {
        if free < needed {
            return Err(DownloadError::DiskFull { needed, free });
        }
    }

    let mut hasher = Sha256::new();
    if have > 0 {
        rep.report(Phase::Rehashing, have, 0, true);
        let keep_going = || control.keep_going();
        match verify::hash_file_into(&target.part, Some(have), &mut hasher, &keep_going) {
            Ok(n) if n == have => {}
            Ok(_) => {
                remove_part(target);
                have = 0;
                hasher = Sha256::new();
            }
            Err(_) if control.is_cancelled() => {
                remove_part(target);
                return Err(DownloadError::Cancelled);
            }
            Err(_) if control.is_paused() => return Err(DownloadError::Paused),
            Err(e) => return Err(DownloadError::Io(e.to_string())),
        }
    }

    let mut reasons = Vec::new();
    for (index, url) in target.urls.iter().enumerate() {
        let mut retries = 0u32;
        loop {
            check_control(control, target)?;
            rep.report(Phase::Connecting, have, index, true);
            let outcome = attempt(
                client,
                cfg,
                target,
                url,
                index,
                &mut meta,
                &mut have,
                &mut hasher,
                control,
                &mut rep,
            )?;
            match outcome {
                Attempt::Complete => {
                    rep.report(Phase::Verifying, have, index, true);
                    let digest = to_hex(&hasher.clone().finalize());
                    if have == target.size && digest.eq_ignore_ascii_case(&target.sha256) {
                        rename_with_retry(&target.part, &target.dest)
                            .map_err(|e| DownloadError::Io(e.to_string()))?;
                        let _ = fs::remove_file(&meta_path);
                        rep.report(Phase::Done, target.size, index, true);
                        return Ok(());
                    }
                    // Wrong bytes from this host: throw them away, try the next one.
                    remove_part(target);
                    have = 0;
                    hasher = Sha256::new();
                    meta = PartMeta {
                        size: target.size,
                        sha256: target.sha256.clone(),
                        ..PartMeta::default()
                    };
                    reasons.push(format!("{}: {HASH_MISMATCH}", host_of(url)));
                    break;
                }
                Attempt::Retry(reason) => {
                    retries += 1;
                    if retries > cfg.retries_per_url {
                        reasons.push(reason);
                        break;
                    }
                    let wait = Duration::from_millis(500u64 << (retries - 1).min(4));
                    sleep_checking(control, wait);
                }
                Attempt::NextUrl(reason) => {
                    reasons.push(reason);
                    break;
                }
            }
        }
    }
    Err(DownloadError::AllSourcesFailed(reasons))
}

fn check_control(control: &Control, target: &Target) -> Result<(), DownloadError> {
    if control.is_cancelled() {
        remove_part(target);
        return Err(DownloadError::Cancelled);
    }
    if control.is_paused() {
        return Err(DownloadError::Paused);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn attempt(
    client: &reqwest::blocking::Client,
    cfg: &NetConfig,
    target: &Target,
    url: &str,
    index: usize,
    meta: &mut PartMeta,
    have: &mut u64,
    hasher: &mut Sha256,
    control: &Control,
    rep: &mut Reporter<'_>,
) -> Result<Attempt, DownloadError> {
    let host = host_of(url);
    if *have == target.size {
        // Everything is on disk already; only the hash check is left.
        return Ok(Attempt::Complete);
    }
    let mut req = client.get(url);
    if *have > 0 {
        req = req.header(RANGE, format!("bytes={}-", *have));
        if meta.url == url {
            if let Some(validator) = meta.validator() {
                req = req.header(IF_RANGE, validator);
            }
        }
    }
    let mut resp = match req.send() {
        Ok(resp) => resp,
        Err(e) if e.is_redirect() => {
            return Ok(Attempt::NextUrl(format!("{host}: redirect refused")))
        }
        Err(e) if e.is_builder() => return Ok(Attempt::NextUrl(format!("{host}: bad address"))),
        Err(e) => {
            return Ok(Attempt::Retry(format!(
                "network: {host}: {}",
                short_error(&e)
            )))
        }
    };
    let status = resp.status().as_u16();
    match status {
        206 => {
            let range = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range);
            match range {
                Some((start, total))
                    if start == *have && total.is_none_or(|t| t == target.size) => {}
                Some((_, Some(total))) if total != target.size => {
                    return Ok(Attempt::NextUrl(format!(
                        "{host}: the file has a different size"
                    )))
                }
                _ => {
                    // The range does not line up with what we have: start over.
                    restart(target, have, hasher)?;
                    return Ok(Attempt::Retry(format!("{host}: range did not match")));
                }
            }
        }
        200 => {
            if let Some(len) = header_u64(&resp, CONTENT_LENGTH.as_str()) {
                if len != target.size {
                    return Ok(Attempt::NextUrl(format!(
                        "{host}: the file has a different size"
                    )));
                }
            }
            if *have > 0 {
                // The server ignored the range or the file changed (If-Range mismatch).
                restart(target, have, hasher)?;
            }
        }
        416 => {
            restart(target, have, hasher)?;
            return Ok(Attempt::Retry(format!("{host}: range not satisfiable")));
        }
        401 | 403 | 404 | 410 => {
            return Ok(Attempt::NextUrl(format!("{host}: HTTP {status}")));
        }
        408 | 429 | 500..=599 => {
            return Ok(Attempt::Retry(format!("network: {host}: HTTP {status}")));
        }
        _ => return Ok(Attempt::NextUrl(format!("{host}: HTTP {status}"))),
    }

    meta.url = url.to_string();
    meta.etag = header_string(&resp, ETAG.as_str());
    meta.last_modified = header_string(&resp, LAST_MODIFIED.as_str());
    write_meta(&target.meta_path(), meta)?;

    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&target.part)
        .map_err(|e| io_error(e, target, *have))?;
    let session_start = Instant::now();
    let session_base = *have;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if control.is_cancelled() {
            drop(file);
            remove_part(target);
            return Err(DownloadError::Cancelled);
        }
        if control.is_paused() {
            file.flush().map_err(|e| io_error(e, target, *have))?;
            rep.report(Phase::Downloading, *have, index, true);
            return Err(DownloadError::Paused);
        }
        let n = match resp.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                file.flush().ok();
                return Ok(Attempt::Retry(format!(
                    "network: {host}: connection dropped ({})",
                    e.kind()
                )));
            }
        };
        if *have + n as u64 > target.size {
            drop(file);
            remove_part(target);
            *have = 0;
            *hasher = Sha256::new();
            return Ok(Attempt::NextUrl(format!(
                "{host}: sent more data than expected"
            )));
        }
        file.write_all(&buf[..n])
            .map_err(|e| io_error(e, target, *have))?;
        hasher.update(&buf[..n]);
        *have += n as u64;
        rep.report(Phase::Downloading, *have, index, false);
        throttle(cfg, session_start, *have - session_base, control);
    }
    file.sync_all().map_err(|e| io_error(e, target, *have))?;
    drop(file);
    rep.report(Phase::Downloading, *have, index, true);
    if *have == target.size {
        Ok(Attempt::Complete)
    } else {
        Ok(Attempt::Retry(format!(
            "network: {host}: the connection ended early"
        )))
    }
}

fn restart(target: &Target, have: &mut u64, hasher: &mut Sha256) -> Result<(), DownloadError> {
    if target.part.exists() {
        File::create(&target.part).map_err(|e| DownloadError::Io(e.to_string()))?;
    }
    *have = 0;
    *hasher = Sha256::new();
    Ok(())
}

fn io_error(e: std::io::Error, target: &Target, have: u64) -> DownloadError {
    if disk::is_disk_full(&e) {
        let free = target.part.parent().and_then(disk::free_bytes).unwrap_or(0);
        DownloadError::DiskFull {
            needed: target.size.saturating_sub(have),
            free,
        }
    } else {
        DownloadError::Io(e.to_string())
    }
}

fn throttle(cfg: &NetConfig, start: Instant, bytes: u64, control: &Control) {
    let Some(limit) = cfg.bandwidth_limit_bps.filter(|l| *l > 0) else {
        return;
    };
    let expected = Duration::from_secs_f64(bytes as f64 / limit as f64);
    let elapsed = start.elapsed();
    if expected > elapsed {
        sleep_checking(control, expected - elapsed);
    }
}

fn sleep_checking(control: &Control, total: Duration) {
    let deadline = Instant::now() + total;
    while Instant::now() < deadline && control.keep_going() {
        std::thread::sleep(Duration::from_millis(25).min(deadline - Instant::now()));
    }
}

/// `bytes 100-199/1000` → (100, Some(1000)); `bytes 100-199/*` → (100, None).
pub fn parse_content_range(value: &str) -> Option<(u64, Option<u64>)> {
    let rest = value.trim().strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let (start, _end) = range.split_once('-')?;
    let start = start.trim().parse().ok()?;
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse().ok()?),
    };
    Some((start, total))
}

fn header_string(resp: &reqwest::blocking::Response, name: &str) -> Option<String> {
    resp.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

fn header_u64(resp: &reqwest::blocking::Response, name: &str) -> Option<u64> {
    header_string(resp, name).and_then(|v| v.trim().parse().ok())
}

fn file_len(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().map(|m| m.len())
}

fn host_of(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| "source".into())
}

fn short_error(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        "timed out"
    } else if e.is_connect() {
        "could not connect"
    } else {
        "request failed"
    }
}

/// Rename with retries: antivirus scanners briefly lock new files (sharing violation).
pub fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last = None;
    for attempt in 0..20 {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if disk::is_sharing_violation(&e) => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(100 * (attempt + 1).min(5)));
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("rename failed")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_message_maps_back_to_its_kind() {
        let cases = [
            DownloadError::Offline,
            DownloadError::DiskFull {
                needed: 10,
                free: 1,
            },
            DownloadError::AllSourcesFailed(vec!["network: timed out".into()]),
            DownloadError::AllSourcesFailed(vec![format!("huggingface.co: {HASH_MISMATCH}")]),
            DownloadError::AllSourcesFailed(vec!["github.com: HTTP 404".into()]),
            DownloadError::Io("denied".into()),
            DownloadError::Metered,
        ];
        let kinds: Vec<&str> = cases.iter().map(|e| e.kind()).collect();
        assert_eq!(
            kinds,
            [
                "offline",
                "disk_full",
                "network",
                "hash_mismatch",
                "source_failed",
                "io",
                "metered"
            ]
        );
        for error in &cases {
            assert_eq!(
                error_kind_of(&error.user_message()),
                error.kind(),
                "{error:?}"
            );
        }
        assert_eq!(
            error_kind_of("The downloaded file did not match the pinned hash."),
            "hash_mismatch"
        );
        assert_eq!(error_kind_of("Something else"), "other");
        assert_eq!(error_kind_of(METERED_WAIT), "metered");
    }

    #[test]
    fn pause_resume_and_hash_fail() {
        let mut job = DownloadJob::queued("answers", 100);
        job.start();
        job.add_bytes(40);
        assert_eq!(job.progress_pct(), Some(40));
        job.pause();
        assert_eq!(job.state, DownloadState::Paused);
        job.resume();
        job.add_bytes(60);
        assert_eq!(job.state, DownloadState::Verifying);
        job.finish_verify(false);
        assert_eq!(job.state, DownloadState::Failed);
        assert_eq!(state_label(job.state), "Failed");
        assert_eq!(state_key(DownloadState::WaitingForInternet), "waiting");
        job.start();
        assert_eq!(job.state, DownloadState::Downloading);
    }

    #[test]
    fn content_range_parsing() {
        assert_eq!(
            parse_content_range("bytes 100-199/1000"),
            Some((100, Some(1000)))
        );
        assert_eq!(parse_content_range("bytes 5-9/*"), Some((5, None)));
        assert_eq!(parse_content_range("items 1-2/3"), None);
    }

    #[test]
    fn weak_etags_are_not_validators() {
        let mut meta = PartMeta {
            etag: Some("W/\"x\"".into()),
            last_modified: Some("Tue, 22 Dec 2026 10:00:00 GMT".into()),
            ..PartMeta::default()
        };
        assert_eq!(
            meta.validator().as_deref(),
            Some("Tue, 22 Dec 2026 10:00:00 GMT")
        );
        meta.etag = Some("\"strong\"".into());
        assert_eq!(meta.validator().as_deref(), Some("\"strong\""));
    }

    #[test]
    fn network_errors_are_recognised() {
        let net = DownloadError::AllSourcesFailed(vec!["network: a: timed out".into()]);
        assert!(net.is_network());
        let not = DownloadError::AllSourcesFailed(vec!["a: HTTP 404".into()]);
        assert!(!not.is_network());
        assert!(DownloadError::DiskFull {
            needed: 2_000_000_000,
            free: 1_000_000
        }
        .user_message()
        .contains("2.0 GB"));
    }
}
