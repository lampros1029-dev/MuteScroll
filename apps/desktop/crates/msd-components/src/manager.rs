//! The Components manager: one row per manifest component, a sequential download queue on its
//! own thread, pause / resume / cancel / verify / remove / move / import, and progress events.
//!
//! Every method returns quickly; downloads, verification and unpacking happen on a worker thread
//! (blocking reqwest must never run inside an async runtime).

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use msd_types::api::{ComponentProgress, ComponentState};

use crate::disk;
use crate::download::{self, state_key, Control, DownloadError, DownloadJob, DownloadState, Phase};
use crate::extract::{self, InstallMarker};
use crate::manifest::{Component, Kind, Layout, Manifest, Role};
use crate::net::{self, NetConfig};
use crate::power;
use crate::verify;

/// Progress listener (the Tauri layer emits `components://progress`).
pub type Listener = Arc<dyn Fn(&ComponentProgress) + Send + Sync>;

/// How long a row waits before retrying after the internet went away.
const WAIT_FOR_INTERNET: Duration = Duration::from_secs(30);

struct Row {
    job: DownloadJob,
    control: Arc<Control>,
    speed_bps: Option<u64>,
    eta_secs: Option<u64>,
}

struct Inner {
    rows: BTreeMap<String, Row>,
    queue: VecDeque<String>,
    active: Option<String>,
    worker: bool,
}

pub struct Manager {
    manifest: Manifest,
    layout: RwLock<Layout>,
    net: RwLock<NetConfig>,
    inner: Mutex<Inner>,
    listener: RwLock<Option<Listener>>,
}

impl Manager {
    /// Load the state of every component from disk. Nothing downloads until `start`.
    pub fn new(
        manifest: Manifest,
        components_dir: impl Into<PathBuf>,
        net: NetConfig,
    ) -> Arc<Self> {
        let layout = Layout::new(components_dir);
        let mut rows = BTreeMap::new();
        for c in &manifest.components {
            rows.insert(c.id.clone(), Row::from_disk(c, &layout));
        }
        Arc::new(Self {
            manifest,
            layout: RwLock::new(layout),
            net: RwLock::new(net),
            inner: Mutex::new(Inner {
                rows,
                queue: VecDeque::new(),
                active: None,
                worker: false,
            }),
            listener: RwLock::new(None),
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn layout(&self) -> Layout {
        self.layout
            .read()
            .map(|l| l.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    pub fn set_listener(&self, listener: Option<Listener>) {
        if let Ok(mut slot) = self.listener.write() {
            *slot = listener;
        }
    }

    pub fn set_net(&self, net: NetConfig) {
        if let Ok(mut slot) = self.net.write() {
            *slot = net;
        }
    }

    pub fn net(&self) -> NetConfig {
        self.net.read().map(|n| n.clone()).unwrap_or_default()
    }

    /// Rows in manifest order.
    pub fn list(&self) -> Vec<ComponentState> {
        let inner = self.lock();
        self.manifest
            .components
            .iter()
            .filter_map(|c| inner.rows.get(&c.id).map(|row| self.state_of(c, row)))
            .collect()
    }

    pub fn get(&self, id: &str) -> Result<ComponentState, String> {
        let c = self.component(id)?;
        let inner = self.lock();
        let row = inner.rows.get(id).ok_or_else(not_on_pc)?;
        Ok(self.state_of(c, row))
    }

    pub fn is_ready(&self, id: &str) -> bool {
        self.lock()
            .rows
            .get(id)
            .is_some_and(|r| r.job.state == DownloadState::Ready)
    }

    /// Path of a ready model file, or the executable of a ready runtime.
    pub fn ready_path(&self, id: &str) -> Option<PathBuf> {
        if !self.is_ready(id) {
            return None;
        }
        let c = self.manifest.get(id)?;
        let layout = self.layout();
        match c.kind {
            Kind::Model => Some(layout.file_path(c)),
            Kind::Zip => layout.executable(c),
        }
    }

    /// Queue a download (or resume a paused one). Ready rows stay ready.
    pub fn start(self: &Arc<Self>, id: &str) -> Result<ComponentState, String> {
        self.component(id)?;
        {
            let mut guard = self.lock();
            let inner = &mut *guard;
            let row = inner.rows.get_mut(id).ok_or_else(not_on_pc)?;
            if row.job.state != DownloadState::Ready {
                // A run that is still stopping (paused or cancelled) keeps its old switch;
                // the row goes back in the queue and starts again once that run returns.
                let stopping = row.control.is_paused() || row.control.is_cancelled();
                let running = inner.active.as_deref() == Some(id) && !stopping;
                if !running {
                    row.control = Control::new();
                    row.job.error = None;
                    row.job.state = DownloadState::Queued;
                    if !inner.queue.iter().any(|q| q == id) {
                        inner.queue.push_back(id.to_string());
                    }
                }
            }
        }
        self.emit(id);
        self.ensure_worker();
        self.get(id)
    }

    /// Queue every component that is not ready, runtime first.
    pub fn start_all(self: &Arc<Self>) -> Vec<ComponentState> {
        let ids: Vec<String> = self
            .manifest
            .components
            .iter()
            .map(|c| c.id.clone())
            .collect();
        for id in ids {
            let _ = self.start(&id);
        }
        self.list()
    }

    pub fn pause(&self, id: &str) -> Result<ComponentState, String> {
        self.component(id)?;
        {
            let mut inner = self.lock();
            let active = inner.active.as_deref() == Some(id);
            inner.queue.retain(|q| q != id);
            let row = inner.rows.get_mut(id).ok_or_else(not_on_pc)?;
            if matches!(
                row.job.state,
                DownloadState::Downloading
                    | DownloadState::Queued
                    | DownloadState::WaitingForInternet
            ) {
                row.control.pause();
                if !active || row.job.state != DownloadState::Downloading {
                    row.job.state = DownloadState::Paused;
                    row.speed_bps = None;
                    row.eta_secs = None;
                }
            }
        }
        self.emit(id);
        self.get(id)
    }

    pub fn resume(self: &Arc<Self>, id: &str) -> Result<ComponentState, String> {
        self.start(id)
    }

    /// Stop and delete the partial file. Ready files are kept (use `remove`).
    pub fn cancel(&self, id: &str) -> Result<ComponentState, String> {
        let c = self.component(id)?;
        let active;
        {
            let mut inner = self.lock();
            active = inner.active.as_deref() == Some(id);
            inner.queue.retain(|q| q != id);
            let row = inner.rows.get_mut(id).ok_or_else(not_on_pc)?;
            if row.job.state != DownloadState::Ready {
                row.control.cancel();
                if !active {
                    row.job.cancel();
                    row.speed_bps = None;
                    row.eta_secs = None;
                }
            }
        }
        if !active {
            let layout = self.layout();
            let part = layout.part_path(c);
            let _ = fs::remove_file(&part);
            let _ = fs::remove_file(target_for(c, &layout).meta_path());
        }
        self.emit(id);
        self.get(id)
    }

    /// Re-hash a ready file. A mismatch deletes it and marks the row failed (Repair re-downloads).
    pub fn verify(&self, id: &str) -> Result<ComponentState, String> {
        let c = self.component(id)?.clone();
        let layout = self.layout();
        let ok = match c.kind {
            Kind::Model => {
                let path = layout.file_path(&c);
                path.is_file() && verify::file_matches(&path, &c.sha256).unwrap_or(false)
            }
            Kind::Zip => {
                let archive = layout.file_path(&c);
                let installed = layout.install_dir(&c).is_some_and(|dir| {
                    extract::is_installed(&dir, &c.sha256, c.executable.as_deref())
                });
                let archive_ok =
                    !archive.exists() || verify::file_matches(&archive, &c.sha256).unwrap_or(false);
                installed && archive_ok
            }
        };
        {
            let mut inner = self.lock();
            if inner.active.as_deref() == Some(id) {
                return Err("This component is still downloading.".into());
            }
            let row = inner.rows.get_mut(id).ok_or_else(not_on_pc)?;
            if ok {
                row.job.state = DownloadState::Ready;
                row.job.received = c.size;
                row.job.error = None;
                write_sidecar(&layout, &c);
            } else if row.job.state == DownloadState::Ready {
                remove_files(&layout, &c);
                row.job = DownloadJob::queued(c.id.clone(), c.size);
                row.job.fail(
                    "The file did not match the pinned hash, so it was removed. Download it again.",
                );
            }
        }
        self.emit(id);
        self.get(id)
    }

    /// Re-hash every ready component. Returns the ids that failed.
    pub fn verify_all(&self) -> Vec<String> {
        let ids: Vec<String> = self
            .manifest
            .components
            .iter()
            .map(|c| c.id.clone())
            .collect();
        ids.into_iter()
            .filter(|id| self.is_ready(id))
            .filter(|id| self.verify(id).map(|s| s.status != "ready").unwrap_or(true))
            .collect()
    }

    /// Delete the downloaded files (frees the space). The row goes back to queued.
    pub fn remove(&self, id: &str) -> Result<ComponentState, String> {
        let c = self.component(id)?.clone();
        {
            let mut inner = self.lock();
            if inner.active.as_deref() == Some(id) {
                return Err("Cancel the download first.".into());
            }
            inner.queue.retain(|q| q != id);
            let layout = self.layout();
            remove_files(&layout, &c);
            let row = inner.rows.get_mut(id).ok_or_else(not_on_pc)?;
            row.job = DownloadJob::queued(c.id.clone(), c.size);
            row.speed_bps = None;
            row.eta_secs = None;
        }
        self.emit(id);
        self.get(id)
    }

    /// Accept a file from disk only if its SHA-256 equals the compiled-in hash.
    pub fn import_file(&self, id: &str, source: &Path) -> Result<ComponentState, String> {
        let c = self.component(id)?.clone();
        if self.lock().active.as_deref() == Some(id) {
            return Err("Cancel the download first.".into());
        }
        let len = fs::metadata(source)
            .map_err(|_| "That file could not be read.".to_string())?
            .len();
        if len != c.size || !verify::file_matches(source, &c.sha256).unwrap_or(false) {
            return Err(
                "That file is not the one MuteScroll Desktop expects (its hash does not match)."
                    .into(),
            );
        }
        let layout = self.layout();
        let dest = layout.file_path(&c);
        if let Some(dir) = dest.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = dest.with_extension("import.tmp");
        fs::copy(source, &tmp).map_err(|e| format!("Could not copy the file: {e}"))?;
        download::rename_with_retry(&tmp, &dest).map_err(|e| e.to_string())?;
        if c.kind == Kind::Zip {
            install_archive(&layout, &c)?;
        }
        write_sidecar(&layout, &c);
        {
            let mut inner = self.lock();
            let row = inner.rows.get_mut(id).ok_or_else(not_on_pc)?;
            row.job.state = DownloadState::Ready;
            row.job.received = c.size;
            row.job.error = None;
        }
        self.emit(id);
        self.get(id)
    }

    /// Move every component to another folder (for example another drive). Nothing may be
    /// downloading. The caller saves the new folder in settings.
    pub fn move_to(&self, new_root: &Path) -> Result<Vec<ComponentState>, String> {
        {
            let inner = self.lock();
            if inner.active.is_some() || !inner.queue.is_empty() {
                return Err("Pause the downloads before moving the files.".into());
            }
        }
        let old = self.layout();
        if same_path(&old.root, new_root) {
            return Ok(self.list());
        }
        let needed: u64 = self
            .manifest
            .components
            .iter()
            .filter(|c| self.is_ready(&c.id))
            .map(|c| c.size)
            .sum();
        if let Some(free) = disk::free_bytes(new_root) {
            if free < needed + (1 << 30) {
                return Err(format!(
                    "That drive has {} free; the files need {}.",
                    disk::human_size(free),
                    disk::human_size(needed)
                ));
            }
        }
        fs::create_dir_all(new_root).map_err(|e| format!("Could not create that folder: {e}"))?;
        let new = Layout::new(new_root);
        for entry in ["models", "runtime", "downloads"] {
            let from = old.root.join(entry);
            if from.exists() {
                move_tree(&from, &new.root.join(entry))
                    .map_err(|e| format!("Could not move the files: {e}"))?;
            }
        }
        if let Ok(mut layout) = self.layout.write() {
            *layout = new.clone();
        }
        {
            let mut inner = self.lock();
            for c in &self.manifest.components {
                inner.rows.insert(c.id.clone(), Row::from_disk(c, &new));
            }
        }
        Ok(self.list())
    }

    /// Block until nothing is queued or downloading (tests and the fetch example).
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            {
                let inner = self.lock();
                if inner.active.is_none() && inner.queue.is_empty() && !inner.worker {
                    return true;
                }
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn free_bytes(&self) -> Option<u64> {
        disk::free_bytes(&self.layout().root)
    }

    // -- internals -------------------------------------------------------------------------

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn component(&self, id: &str) -> Result<&Component, String> {
        self.manifest.get(id).ok_or_else(not_on_pc)
    }

    fn state_of(&self, c: &Component, row: &Row) -> ComponentState {
        let layout = self.layout();
        let folder = match c.kind {
            Kind::Model => layout.models_dir(),
            Kind::Zip => layout.install_dir(c).unwrap_or_else(|| layout.root.clone()),
        };
        ComponentState {
            id: c.id.clone(),
            status: state_key(row.job.state).to_string(),
            progress: row.job.progress_pct(),
            received: Some(row.job.received),
            total: Some(row.job.total),
            name: Some(c.name.clone()),
            purpose: Some(c.purpose.clone()),
            role: Some(role_key(c.role).to_string()),
            version: Some(c.version.clone()),
            model_name: c.model_name.clone(),
            license: Some(c.license.clone()),
            source_host: c.source.clone(),
            speed_bps: row.speed_bps,
            eta_secs: row.eta_secs,
            error: row.job.error.clone(),
            folder: Some(folder.display().to_string()),
        }
    }

    fn emit(&self, id: &str) {
        let Some(listener) = self.listener.read().ok().and_then(|l| l.clone()) else {
            return;
        };
        let event = {
            let inner = self.lock();
            let Some(row) = inner.rows.get(id) else {
                return;
            };
            ComponentProgress {
                id: id.to_string(),
                status: state_key(row.job.state).to_string(),
                received: row.job.received,
                total: row.job.total,
                progress: row.job.progress_pct(),
                speed_bps: row.speed_bps,
                eta_secs: row.eta_secs,
                error: row.job.error.clone(),
            }
        };
        listener(&event);
    }

    fn ensure_worker(self: &Arc<Self>) {
        {
            let mut inner = self.lock();
            if inner.worker {
                return;
            }
            inner.worker = true;
        }
        let me = Arc::clone(self);
        std::thread::Builder::new()
            .name("msd-components".into())
            .spawn(move || me.worker_loop())
            .ok();
    }

    fn worker_loop(self: Arc<Self>) {
        let mut client: Option<(reqwest::blocking::Client, NetConfig)> = None;
        loop {
            let next = {
                let mut inner = self.lock();
                match inner.queue.pop_front() {
                    Some(id) => {
                        inner.active = Some(id.clone());
                        if let Some(row) = inner.rows.get_mut(&id) {
                            row.job.state = DownloadState::Downloading;
                        }
                        Some(id)
                    }
                    None => {
                        inner.active = None;
                        inner.worker = false;
                        None
                    }
                }
            };
            let Some(id) = next else { return };
            self.emit(&id);
            let cfg = self.net();
            let reuse = client.as_ref().is_some_and(|(_, used)| {
                used.proxy == cfg.proxy && used.allow_loopback_http == cfg.allow_loopback_http
            });
            if !reuse {
                client = match net::build_client(&cfg) {
                    Ok(c) => Some((c, cfg.clone())),
                    Err(message) => {
                        self.finish(&id, Err(DownloadError::Io(message)));
                        continue;
                    }
                };
            }
            let http = &client.as_ref().expect("client was just built").0;
            let result = self.run_one(http, &cfg, &id);
            self.finish(&id, result);
        }
    }

    fn run_one(
        &self,
        http: &reqwest::blocking::Client,
        cfg: &NetConfig,
        id: &str,
    ) -> Result<(), DownloadError> {
        let c = self
            .manifest
            .get(id)
            .ok_or(DownloadError::Io("unknown component".into()))?;
        let layout = self.layout();
        let control = {
            let inner = self.lock();
            inner
                .rows
                .get(id)
                .map(|r| Arc::clone(&r.control))
                .ok_or(DownloadError::Io("unknown component".into()))?
        };
        let target = target_for(c, &layout);
        // Windows does not sleep mid-download on AC power; on battery it may (plan 4.3).
        let mut awake = power::AwakeGuard::begin();
        let mut on_progress = |p: &download::Progress| {
            awake.refresh();
            {
                let mut inner = self.lock();
                if let Some(row) = inner.rows.get_mut(id) {
                    row.job.received = p.received;
                    row.job.state = match p.phase {
                        Phase::Verifying | Phase::Done => DownloadState::Verifying,
                        _ => DownloadState::Downloading,
                    };
                    row.speed_bps = p.speed_bps;
                    row.eta_secs = p.eta_secs;
                }
            }
            self.emit(id);
        };
        download::fetch(http, cfg, &target, &control, &mut on_progress)?;
        if c.kind == Kind::Zip {
            {
                let mut inner = self.lock();
                if let Some(row) = inner.rows.get_mut(id) {
                    row.job.state = DownloadState::Verifying;
                }
            }
            self.emit(id);
            install_archive(&layout, c).map_err(DownloadError::Io)?;
        }
        write_sidecar(&layout, c);
        Ok(())
    }

    fn finish(self: &Arc<Self>, id: &str, result: Result<(), DownloadError>) {
        let mut retry_later = false;
        {
            let mut inner = self.lock();
            inner.active = None;
            if let Some(row) = inner.rows.get_mut(id) {
                row.speed_bps = None;
                row.eta_secs = None;
                match result {
                    Ok(()) => {
                        row.job.state = DownloadState::Ready;
                        row.job.received = row.job.total;
                        row.job.error = None;
                    }
                    Err(DownloadError::Paused) => row.job.state = DownloadState::Paused,
                    Err(DownloadError::Cancelled) => row.job.cancel(),
                    Err(DownloadError::Offline) => {
                        row.job.state = DownloadState::WaitingForInternet;
                        row.job.error = Some(DownloadError::Offline.user_message());
                    }
                    Err(ref e) if e.is_network() => {
                        row.job.state = DownloadState::WaitingForInternet;
                        row.job.error = Some(e.user_message());
                        retry_later = true;
                    }
                    Err(e) => row.job.fail(e.user_message()),
                }
            }
        }
        self.emit(id);
        if retry_later {
            let me = Arc::clone(self);
            let id = id.to_string();
            std::thread::spawn(move || {
                std::thread::sleep(WAIT_FOR_INTERNET);
                let waiting = me
                    .lock()
                    .rows
                    .get(&id)
                    .is_some_and(|r| r.job.state == DownloadState::WaitingForInternet);
                if waiting {
                    let _ = me.start(&id);
                }
            });
        }
    }
}

impl Row {
    fn from_disk(c: &Component, layout: &Layout) -> Self {
        let mut job = DownloadJob::queued(c.id.clone(), c.size);
        if quick_ready(c, layout) {
            job.state = DownloadState::Ready;
            job.received = c.size;
        } else if let Ok(meta) = fs::metadata(layout.part_path(c)) {
            job.state = DownloadState::Paused;
            job.received = meta.len().min(c.size);
        }
        Self {
            job,
            control: Control::new(),
            speed_bps: None,
            eta_secs: None,
        }
    }
}

/// Startup check (plan 7.7 quick self-test): size plus the hash recorded at verification.
pub fn quick_ready(c: &Component, layout: &Layout) -> bool {
    match c.kind {
        Kind::Model => {
            let path = layout.file_path(c);
            fs::metadata(&path).is_ok_and(|m| m.len() == c.size)
                && read_sidecar(&path).is_some_and(|h| h.eq_ignore_ascii_case(&c.sha256))
        }
        Kind::Zip => layout
            .install_dir(c)
            .is_some_and(|dir| extract::is_installed(&dir, &c.sha256, c.executable.as_deref())),
    }
}

fn target_for(c: &Component, layout: &Layout) -> download::Target {
    download::Target {
        id: c.id.clone(),
        urls: c.urls.clone(),
        size: c.size,
        sha256: c.sha256.clone(),
        dest: layout.file_path(c),
        part: layout.part_path(c),
    }
}

fn install_archive(layout: &Layout, c: &Component) -> Result<(), String> {
    let dir = layout
        .install_dir(c)
        .ok_or_else(|| "The runtime has no install folder.".to_string())?;
    let marker = InstallMarker {
        id: c.id.clone(),
        version: c.version.clone(),
        sha256: c.sha256.clone(),
        files: 0,
    };
    extract::install_zip(&layout.file_path(c), &dir, &marker, c.executable.as_deref())
        .map_err(|e| format!("Could not unpack the answer engine: {e}"))
}

fn sidecar_path(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".sha256");
    PathBuf::from(name)
}

fn read_sidecar(file: &Path) -> Option<String> {
    fs::read_to_string(sidecar_path(file))
        .ok()
        .map(|s| s.trim().to_string())
}

fn write_sidecar(layout: &Layout, c: &Component) {
    let _ = fs::write(sidecar_path(&layout.file_path(c)), &c.sha256);
}

fn remove_files(layout: &Layout, c: &Component) {
    let file = layout.file_path(c);
    let _ = fs::remove_file(&file);
    let _ = fs::remove_file(sidecar_path(&file));
    let target = target_for(c, layout);
    let _ = fs::remove_file(&target.part);
    let _ = fs::remove_file(target.meta_path());
    if let Some(dir) = layout.install_dir(c) {
        let _ = fs::remove_dir_all(dir);
    }
}

fn move_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Different volume: copy, then delete the old copy.
    copy_tree(from, to)?;
    fs::remove_dir_all(from)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else {
            fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

fn role_key(role: Role) -> &'static str {
    match role {
        Role::Runtime => "runtime",
        Role::Embed => "embed",
        Role::Chat => "chat",
        Role::Rerank => "rerank",
    }
}

fn not_on_pc() -> String {
    "That component is not on this PC.".to_string()
}
