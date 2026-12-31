//! The Components manager: one row per manifest component, a sequential download queue on its
//! own thread, pause / resume / cancel / verify / remove / move / import, and progress events.
//!
//! Every method returns quickly; downloads, verification and unpacking happen on a worker thread
//! (blocking reqwest must never run inside an async runtime).

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use msd_types::api::{ComponentProgress, ComponentState};

use crate::datafolder;
use crate::disk;
use crate::download::{self, state_key, Control, DownloadError, DownloadJob, DownloadState, Phase};
use crate::extract::{self, InstallMarker};
use crate::manifest::{Component, Kind, Layout, Manifest, Role};
use crate::net::{self, CostProbe, NetConfig, NetCost};
use crate::power;
use crate::remote;
use crate::server_files;
use crate::verify;

/// Progress listener (the Tauri layer emits `components://progress`).
pub type Listener = Arc<dyn Fn(&ComponentProgress) + Send + Sync>;

/// How long a row waits before retrying after the internet went away.
const WAIT_FOR_INTERNET: Duration = Duration::from_secs(30);

/// How often a row held by a metered connection checks the connection again.
const METERED_RECHECK: Duration = Duration::from_secs(30);

/// How long `remove` waits for a model server to let go of its file (a load that was told to
/// stop ends within about 2 s).
const REMOVE_WAIT: Duration = Duration::from_secs(4);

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
    /// The app's folder, where the installer puts the runtime (`None`: downloads only).
    app_dir: RwLock<Option<PathBuf>>,
    /// `HKCU` key that records a moved models folder for the uninstaller (`None`: off).
    models_root_key: RwLock<Option<String>>,
    /// Reads the connection cost (`None`: unknown, never metered).
    cost_probe: RwLock<Option<CostProbe>>,
    /// The person allowed downloads on the current metered connection. Cleared once the
    /// connection is seen unmetered (a later metered connection asks again) and at restart.
    metered_allowed: AtomicBool,
    metered_recheck: RwLock<Duration>,
}

impl Manager {
    /// Load the state of every component from disk. Nothing downloads until `start`.
    pub fn new(
        manifest: Manifest,
        components_dir: impl Into<PathBuf>,
        net: NetConfig,
    ) -> Arc<Self> {
        let layout = Layout::new(components_dir);
        let app_dir = server_files::app_dir();
        for c in manifest.components.iter().filter(|c| c.kind == Kind::Zip) {
            server_files::revalidate_damage(c, &layout, app_dir.as_deref());
        }
        let mut rows = BTreeMap::new();
        for c in &manifest.components {
            rows.insert(c.id.clone(), Row::from_disk(c, &layout, app_dir.as_deref()));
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
            app_dir: RwLock::new(app_dir),
            models_root_key: RwLock::new(Some(datafolder::REG_KEY.to_string())),
            cost_probe: RwLock::new(None),
            metered_allowed: AtomicBool::new(false),
            metered_recheck: RwLock::new(METERED_RECHECK),
        })
    }

    /// Read the connection cost with `probe` (the app passes `msd_hw::net::connection_cost`;
    /// tests a fake). Without one the connection counts as unknown, which never holds a download.
    pub fn set_cost_probe(&self, probe: Option<CostProbe>) {
        if let Ok(mut slot) = self.cost_probe.write() {
            *slot = probe;
        }
    }

    /// How often a row held by a metered connection checks again (30 s; tests use less).
    pub fn set_metered_recheck(&self, every: Duration) {
        if let Ok(mut slot) = self.metered_recheck.write() {
            *slot = every;
        }
    }

    /// What the connection costs now.
    pub fn connection_cost(&self) -> NetCost {
        let probe = self.cost_probe.read().ok().and_then(|p| p.clone());
        probe.map(|p| p()).unwrap_or(NetCost::Unknown)
    }

    /// Downloads may use the current metered connection (the person said "Download now").
    pub fn metered_allowed(&self) -> bool {
        self.metered_allowed.load(Ordering::SeqCst)
    }

    /// "Download now" on a metered connection: allow it until the connection is unmetered again
    /// (or the app restarts), and start every row that waits for that.
    pub fn allow_metered(self: &Arc<Self>) -> Vec<ComponentState> {
        self.metered_allowed.store(true, Ordering::SeqCst);
        self.start_metered_rows();
        self.list()
    }

    /// Start the rows that wait for a metered connection (after "Download now", or when
    /// Settings turned "ask on metered connections" off).
    pub fn start_metered_rows(self: &Arc<Self>) {
        let waiting: Vec<String> = {
            let inner = self.lock();
            let held = |id: &str| inner.rows.get(id).is_some_and(Row::waits_for_metered);
            let ids = self.manifest.components.iter().map(|c| &c.id);
            ids.filter(|id| held(id)).cloned().collect()
        };
        for id in waiting {
            let _ = self.start(&id);
        }
    }

    /// True when the connection is metered, the person has not allowed it and Settings asks.
    fn hold_for_metered(&self, cfg: &NetConfig) -> bool {
        if cfg.offline {
            // Offline mode answers first (the download reports it).
            return false;
        }
        match self.connection_cost() {
            NetCost::Metered => cfg.ask_on_metered && !self.metered_allowed(),
            NetCost::Unmetered => {
                self.metered_allowed.store(false, Ordering::SeqCst);
                false
            }
            NetCost::Unknown => false,
        }
    }

    /// The row waits for an unmetered connection or the person's "Download now"; it checks again
    /// every [`METERED_RECHECK`].
    fn hold_metered(self: &Arc<Self>, id: &str) {
        {
            let mut inner = self.lock();
            inner.active = None;
            if let Some(row) = inner.rows.get_mut(id) {
                row.job.state = DownloadState::WaitingForInternet;
                row.job.error = Some(download::METERED_WAIT.to_string());
                row.speed_bps = None;
                row.eta_secs = None;
            }
        }
        self.emit(id);
        self.recheck_metered_later(id);
    }

    fn metered_recheck_every(&self) -> Duration {
        self.metered_recheck
            .read()
            .map(|d| *d)
            .unwrap_or(METERED_RECHECK)
    }

    /// Start the row again after [`METERED_RECHECK`] if it still waits for the connection.
    fn recheck_metered_later(self: &Arc<Self>, id: &str) {
        let every = self.metered_recheck_every();
        let me = Arc::clone(self);
        let id = id.to_string();
        std::thread::spawn(move || {
            std::thread::sleep(every);
            let waiting = me.lock().rows.get(&id).is_some_and(Row::waits_for_metered);
            if waiting {
                let _ = me.start(&id);
            }
        });
    }

    /// The folder searched for the installer's runtime copy (the app's folder by default).
    pub fn app_dir(&self) -> Option<PathBuf> {
        self.app_dir.read().ok().and_then(|d| d.clone())
    }

    /// Search another folder for the installer's runtime copy (tests), or none.
    pub fn set_app_dir(&self, dir: Option<PathBuf>) {
        let layout = self.layout();
        for c in self
            .manifest
            .components
            .iter()
            .filter(|c| c.kind == Kind::Zip)
        {
            server_files::revalidate_damage(c, &layout, dir.as_deref());
        }
        if let Ok(mut slot) = self.app_dir.write() {
            *slot = dir;
        }
        self.refresh_from_disk(|c| c.kind == Kind::Zip);
    }

    /// The `HKCU` key that records a moved models folder ([`datafolder::REG_KEY`] by default;
    /// tests use a key of their own, `None` turns it off).
    pub fn set_models_root_key(&self, key: Option<String>) {
        if let Ok(mut slot) = self.models_root_key.write() {
            *slot = key;
        }
    }

    /// Re-read the rows `which` selects from disk (not the one downloading).
    fn refresh_from_disk(&self, which: impl Fn(&Component) -> bool) {
        let layout = self.layout();
        let app_dir = self.app_dir();
        let mut inner = self.lock();
        for c in self.manifest.components.iter().filter(|c| which(c)) {
            if inner.active.as_deref() == Some(c.id.as_str()) || inner.queue.contains(&c.id) {
                continue;
            }
            inner
                .rows
                .insert(c.id.clone(), Row::from_disk(c, &layout, app_dir.as_deref()));
        }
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

    /// Ready on disk and not blocked by the signed manifest ([`crate::remote`]).
    pub fn is_ready(&self, id: &str) -> bool {
        !remote::is_blocked(id)
            && self
                .lock()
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
            Kind::Zip => server_files::runtime_executable_in(c, &layout, self.app_dir().as_deref()),
        }
    }

    /// Queue a download (or resume a paused one). Ready rows stay ready. A component the signed
    /// manifest blocks is never queued.
    pub fn start(self: &Arc<Self>, id: &str) -> Result<ComponentState, String> {
        self.component(id)?;
        if remote::is_blocked(id) {
            return self.get(id);
        }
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
                    self.make_way_for(id, inner);
                }
            }
        }
        self.emit(id);
        self.ensure_worker();
        self.get(id)
    }

    /// Search and answers work without this file, so it never holds up one they need.
    fn is_extra(&self, id: &str) -> bool {
        self.manifest
            .get(id)
            .is_some_and(|c| c.role == Role::Rerank)
    }

    /// `id` was queued while an extra file downloads: that one goes back in the queue with its
    /// part kept, and goes on after `id`.
    fn make_way_for(&self, id: &str, inner: &mut Inner) {
        let Some(active) = inner.active.clone() else {
            return;
        };
        if active == id || self.is_extra(id) || !self.is_extra(&active) {
            return;
        }
        if let Some(row) = inner.rows.get_mut(&active) {
            let going_on = !row.control.is_paused() && !row.control.is_cancelled();
            let queued = inner.queue.contains(&active);
            if row.job.state == DownloadState::Downloading && going_on && !queued {
                row.control.pause();
                row.control = Control::new();
                inner.queue.push_back(active);
            }
        }
    }

    /// The next file in the manifest's order (the runtime first, extra files last), whatever the
    /// order they were asked for or resumed in.
    fn take_next(&self, inner: &mut Inner) -> Option<String> {
        let place = |id: &str| {
            let all = &self.manifest.components;
            all.iter().position(|c| c.id == id).unwrap_or(all.len())
        };
        let next = (0..inner.queue.len()).min_by_key(|i| place(&inner.queue[*i]))?;
        inner.queue.remove(next)
    }

    /// The file is downloading or in the queue. A row whose file was never asked for also says
    /// `queued`; it is not pending.
    pub fn is_pending(&self, id: &str) -> bool {
        let inner = self.lock();
        inner.active.as_deref() == Some(id) || inner.queue.iter().any(|q| q == id)
    }

    /// Something is downloading or in the queue.
    pub fn is_busy(&self) -> bool {
        let inner = self.lock();
        inner.active.is_some() || !inner.queue.is_empty()
    }

    /// Pause what downloads, what is in the queue and what waits for a connection. The queue
    /// empties first, so nothing starts in the place of what was paused.
    pub fn pause_all(&self) -> Vec<ComponentState> {
        let (queued, others) = {
            let mut inner = self.lock();
            let queued: Vec<String> = inner.queue.drain(..).collect();
            let waiting = |row: &Row| row.job.state == DownloadState::WaitingForInternet;
            let mut others: Vec<String> = inner.active.iter().cloned().collect();
            others.extend(
                inner
                    .rows
                    .iter()
                    .filter(|(id, row)| waiting(row) && !queued.contains(id))
                    .map(|(id, _)| id.clone()),
            );
            (queued, others)
        };
        for id in queued.iter().chain(&others) {
            let _ = self.pause(id);
        }
        self.list()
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
        let mut damaged_installed = false;
        let ok = match c.kind {
            Kind::Model => {
                let path = layout.file_path(&c);
                path.is_file() && verify::file_matches(&path, &c.sha256).unwrap_or(false)
            }
            Kind::Zip => {
                // The installer's copy next to the app: its server files by size and hash.
                if let Some(dir) = self.installed_runtime_dir(&c) {
                    match server_files::verify_dir(&dir, &c, &|| true) {
                        Ok(()) => server_files::clear_damage(&layout),
                        Err(bad) => {
                            server_files::record_damage(&layout, &dir, &bad);
                            damaged_installed = true;
                        }
                    }
                }
                let archive = layout.file_path(&c);
                let downloaded = layout.install_dir(&c).is_some_and(|dir| {
                    extract::is_installed(&dir, &c.sha256, c.executable.as_deref())
                        && server_files::verify_dir(&dir, &c, &|| true).is_ok()
                });
                let archive_ok =
                    !archive.exists() || verify::file_matches(&archive, &c.sha256).unwrap_or(false);
                let installed_ok = self.installed_runtime_dir(&c).is_some()
                    && !damaged_installed
                    && server_files::installed_usable(&c, &layout, self.app_dir().as_deref());
                installed_ok || (downloaded && archive_ok)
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
                // Only the downloaded copy is removed; the app folder is never touched.
                remove_files(&layout, &c);
                row.job = DownloadJob::queued(c.id.clone(), c.size);
                row.job.fail(if damaged_installed {
                    "Some answer engine files in the app folder are damaged. Download the answer engine again here, or reinstall MuteScroll Desktop."
                } else {
                    "The file did not match the pinned hash, so it was removed. Download it again."
                });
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
        }
        let layout = self.layout();
        // A model server that was just told to stop can hold its file open for a moment longer.
        if !remove_model_file(&layout.file_path(&c), REMOVE_WAIT) {
            return Err("The file is still in use, so it was not removed. Try again.".into());
        }
        {
            let mut inner = self.lock();
            if inner.active.as_deref() == Some(id) {
                return Err("Cancel the download first.".into());
            }
            inner.queue.retain(|q| q != id);
            remove_files(&layout, &c);
            let row = inner.rows.get_mut(id).ok_or_else(not_on_pc)?;
            // The installer's runtime copy stays (it is part of the app), so that row can
            // still be ready.
            *row = Row::from_disk(&c, &layout, self.app_dir().as_deref());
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
            copy_vc_runtime(&layout, &c, self.app_dir().as_deref());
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
        if nested(&old.root, new_root) {
            return Err("Pick a folder outside the current models folder.".into());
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
        // The uninstaller may delete only a folder that is ours: new, empty, or already marked.
        let ours = datafolder::is_empty_or_missing(new_root) || datafolder::has_marker(new_root);
        fs::create_dir_all(new_root).map_err(|e| format!("Could not create that folder: {e}"))?;
        let new = Layout::new(new_root);
        // Outside %LOCALAPPDATA% the folder would inherit the drive's permissions, which often
        // let other accounts write (and plant a DLL next to the runtime). Make what we own
        // private: the whole folder when it is ours, else just our three sub-folders.
        let private = !crate::acl::under_local_app_data(new_root);
        let protect = |when: &str| -> Result<(), String> {
            if !private {
                return Ok(());
            }
            let targets: Vec<PathBuf> = if ours {
                vec![new_root.to_path_buf()]
            } else {
                ["models", "runtime", "downloads"]
                    .iter()
                    .map(|entry| new.root.join(entry))
                    .filter(|p| p.exists())
                    .collect()
            };
            for target in targets {
                crate::acl::make_private(&target)
                    .map_err(|e| format!("Could not protect that folder ({when}): {e}"))?;
            }
            Ok(())
        };
        if !ours && private {
            for entry in ["models", "runtime", "downloads"] {
                fs::create_dir_all(new.root.join(entry))
                    .map_err(|e| format!("Could not create that folder: {e}"))?;
            }
        }
        protect("before the move")?;
        for entry in ["models", "runtime", "downloads"] {
            let from = old.root.join(entry);
            if from.exists() {
                move_tree(&from, &new.root.join(entry))
                    .map_err(|e| format!("Could not move the files: {e}"))?;
            }
        }
        // Files renamed in keep the permissions they had; set them again on the moved tree.
        protect("after the move")?;
        if let Ok(mut layout) = self.layout.write() {
            *layout = new.clone();
        }
        {
            let app_dir = self.app_dir();
            let mut inner = self.lock();
            for c in &self.manifest.components {
                inner
                    .rows
                    .insert(c.id.clone(), Row::from_disk(c, &new, app_dir.as_deref()));
            }
        }
        // Tell the uninstaller (installer/hooks.nsh). The files have moved either way, so a
        // failed marker or registry write does not undo the move.
        let _ = datafolder::mark(new_root, ours);
        if let Some(key) = self.models_root_key.read().ok().and_then(|k| k.clone()) {
            let _ = datafolder::record_models_root(&key, new_root);
        }
        datafolder::release(&old.root);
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

    /// The installer's runtime folder next to the app, when its executable is there.
    fn installed_runtime_dir(&self, c: &Component) -> Option<PathBuf> {
        let dir = server_files::installed_dir(c, self.app_dir().as_deref()?)?;
        let exe = c.executable.as_deref()?;
        dir.join(exe).is_file().then_some(dir)
    }

    fn state_of(&self, c: &Component, row: &Row) -> ComponentState {
        let layout = self.layout();
        let folder = match c.kind {
            Kind::Model => layout.models_dir(),
            // Called with the rows locked: no `ready_path` here.
            Kind::Zip => server_files::runtime_executable_in(c, &layout, self.app_dir().as_deref())
                .and_then(|exe| exe.parent().map(Path::to_path_buf))
                .or_else(|| layout.install_dir(c))
                .unwrap_or_else(|| layout.root.clone()),
        };
        if remote::is_blocked(&c.id) {
            // Not downloaded and not used, whatever is on disk (plan 7.5).
            let mut state = self.state_of_row(c, row, folder);
            state.status = state_key(DownloadState::Failed).to_string();
            state.error = Some(download::BLOCKED.to_string());
            state.error_kind = Some(download::error_kind_of(download::BLOCKED).to_string());
            state.speed_bps = None;
            state.eta_secs = None;
            return state;
        }
        self.state_of_row(c, row, folder)
    }

    fn state_of_row(&self, c: &Component, row: &Row, folder: PathBuf) -> ComponentState {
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
            error_kind: row
                .job
                .error
                .as_deref()
                .map(|e| download::error_kind_of(e).to_string()),
            url: c.urls.first().cloned(),
            in_queue: None,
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
                error_kind: row
                    .job
                    .error
                    .as_deref()
                    .map(|e| download::error_kind_of(e).to_string()),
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
                match self.take_next(&mut inner) {
                    Some(id) => {
                        inner.active = Some(id.clone());
                        // This run's switch, taken here: a pause or a restart of the row from
                        // now on reaches this run.
                        let control = inner.rows.get_mut(&id).map(|row| {
                            row.job.state = DownloadState::Downloading;
                            Arc::clone(&row.control)
                        });
                        Some((id, control.unwrap_or_default()))
                    }
                    None => {
                        inner.active = None;
                        inner.worker = false;
                        None
                    }
                }
            };
            let Some((id, control)) = next else { return };
            if remote::is_blocked(&id) {
                // Blocked while it waited in the queue: it is not downloaded.
                self.finish(&id, Err(DownloadError::Paused));
                continue;
            }
            let cfg = self.net();
            if self.hold_for_metered(&cfg) {
                self.hold_metered(&id);
                continue;
            }
            self.emit(&id);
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
            let result = self.run_one(http, &cfg, &id, &control);
            self.finish(&id, result);
        }
    }

    fn run_one(
        &self,
        http: &reqwest::blocking::Client,
        cfg: &NetConfig,
        id: &str,
        control: &Control,
    ) -> Result<(), DownloadError> {
        let c = self
            .manifest
            .get(id)
            .ok_or(DownloadError::Io("unknown component".into()))?;
        let layout = self.layout();
        let target = target_for(c, &layout);
        // Windows does not sleep mid-download on AC power; on battery it may (plan 4.3).
        let mut awake = power::AwakeGuard::begin();
        // A connection that becomes metered mid-download (a phone hotspot) pauses it: the part
        // is kept and the row waits like one that never started.
        let every = self.metered_recheck_every();
        let mut cost_checked = Instant::now();
        let mut went_metered = false;
        let mut on_progress = |p: &download::Progress| {
            awake.refresh();
            if !went_metered && cost_checked.elapsed() >= every {
                cost_checked = Instant::now();
                if self.hold_for_metered(cfg) {
                    went_metered = true;
                    control.pause();
                }
            }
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
        let fetched = download::fetch(http, cfg, &target, control, &mut on_progress);
        match fetched {
            Err(DownloadError::Paused) if went_metered => return Err(DownloadError::Metered),
            other => other?,
        }
        if c.kind == Kind::Zip {
            {
                let mut inner = self.lock();
                if let Some(row) = inner.rows.get_mut(id) {
                    row.job.state = DownloadState::Verifying;
                }
            }
            self.emit(id);
            install_archive(&layout, c).map_err(DownloadError::Io)?;
            copy_vc_runtime(&layout, c, self.app_dir().as_deref());
        }
        write_sidecar(&layout, c);
        Ok(())
    }

    fn finish(self: &Arc<Self>, id: &str, result: Result<(), DownloadError>) {
        let mut retry_later = false;
        let mut metered = false;
        let mut cancelled = false;
        {
            let mut inner = self.lock();
            inner.active = None;
            if result.is_ok() {
                // Done before it noticed that it should make way: nothing left to fetch.
                inner.queue.retain(|q| q != id);
            }
            // Stopped only to start again later (it made way, or was resumed at once).
            let queued_again = inner.queue.iter().any(|q| q == id);
            if let Some(row) = inner.rows.get_mut(id) {
                row.speed_bps = None;
                row.eta_secs = None;
                match result {
                    Ok(()) => {
                        row.job.state = DownloadState::Ready;
                        row.job.received = row.job.total;
                        row.job.error = None;
                    }
                    Err(DownloadError::Paused) if queued_again => {
                        row.job.state = DownloadState::Queued
                    }
                    Err(_) if row.control.is_cancelled() => {
                        // Also when this run ended before it saw it: it was making way, or its
                        // last try had just failed.
                        row.job.cancel();
                        cancelled = true;
                    }
                    Err(ref e) if e.is_network() && row.control.is_paused() => {
                        row.job.state = DownloadState::Paused
                    }
                    Err(DownloadError::Paused) => row.job.state = DownloadState::Paused,
                    Err(DownloadError::Cancelled) => row.job.cancel(),
                    Err(DownloadError::Offline) => {
                        row.job.state = DownloadState::WaitingForInternet;
                        row.job.error = Some(DownloadError::Offline.user_message());
                    }
                    Err(DownloadError::Metered) => {
                        row.job.state = DownloadState::WaitingForInternet;
                        row.job.error = Some(DownloadError::Metered.user_message());
                        metered = true;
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
        if let Some(c) = self.manifest.get(id).filter(|_| cancelled) {
            let target = target_for(c, &self.layout());
            let _ = fs::remove_file(&target.part);
            let _ = fs::remove_file(target.meta_path());
        }
        self.emit(id);
        if metered {
            self.recheck_metered_later(id);
        }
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
    fn waits_for_metered(&self) -> bool {
        self.job.state == DownloadState::WaitingForInternet
            && self.job.error.as_deref() == Some(download::METERED_WAIT)
    }

    fn from_disk(c: &Component, layout: &Layout, app_dir: Option<&Path>) -> Self {
        let mut job = DownloadJob::queued(c.id.clone(), c.size);
        let installed = c.kind == Kind::Zip && server_files::installed_usable(c, layout, app_dir);
        if installed || quick_ready(c, layout) {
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
        // The signed manifest may add mirrors for the same pinned file (plan 7.5).
        urls: remote::urls_for(&c.id, &c.urls),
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

/// The official runtime zip has no Visual C++ DLLs; the installer ships them next to its own
/// runtime copy. A runtime downloaded later (the installed copy was damaged, or Repair) gets the
/// same DLLs copied from the app folder, so it also starts on a PC without the VC++ runtime.
/// Best effort: nothing to copy when the app folder has none (Windows then needs the system
/// copy).
pub fn copy_vc_runtime(layout: &Layout, c: &Component, app_dir: Option<&Path>) -> usize {
    let (Some(app), Some(dir)) = (app_dir, layout.install_dir(c)) else {
        return 0;
    };
    let Some(installed) = crate::server_files::installed_dir(c, app) else {
        return 0;
    };
    let mut copied = 0;
    for dll in &c.requires_vc_runtime {
        let from = installed.join(dll);
        let to = dir.join(dll);
        if from.is_file() && !to.exists() && fs::copy(&from, &to).is_ok() {
            copied += 1;
        }
    }
    copied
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

/// Delete a model file, trying again for `wait` while another process has it open. `false` when
/// it is still there.
fn remove_model_file(path: &Path, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound && path.exists() => {
                if Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => return true,
        }
    }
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
    if to.exists() && fs::read_dir(to)?.next().is_some() {
        // Merge into a folder that already has files (for example our protected, empty
        // sub-folder after an earlier run): copy, then delete the old copy.
        copy_tree(from, to)?;
        return fs::remove_dir_all(from);
    }
    if to.exists() {
        // An empty folder we made (and protected): rename the contents into it.
        let _ = fs::remove_dir(to);
        if fs::rename(from, to).is_ok() {
            return Ok(());
        }
        fs::create_dir_all(to)?;
    } else if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Different volume: copy, then delete the old copy.
    copy_tree(from, to)?;
    fs::remove_dir_all(from)
}

/// Copy a folder tree without recursion (no stack overflow on deep trees), never copying the
/// destination into itself.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    let skip = resolved(to);
    let mut stack = vec![(from.to_path_buf(), to.to_path_buf())];
    while let Some((src, dst)) = stack.pop() {
        fs::create_dir_all(&dst)?;
        for entry in fs::read_dir(&src)? {
            let entry = entry?;
            let path = entry.path();
            if resolved(&path) == skip {
                continue;
            }
            let dest = dst.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                stack.push((path, dest));
            } else {
                fs::copy(&path, dest)?;
            }
        }
    }
    Ok(())
}

/// The path with its longest existing prefix resolved (symlinks, `..`, case), so a folder that
/// does not exist yet can still be compared with one that does.
pub fn resolved(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut existing = absolute.as_path();
    let mut rest = Vec::new();
    loop {
        if let Ok(canon) = existing.canonicalize() {
            let mut out = canon;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                existing = parent;
            }
            _ => return absolute,
        }
    }
}

/// True when one folder is inside the other (a move there would copy a folder into itself).
fn nested(a: &Path, b: &Path) -> bool {
    let (a, b) = (resolved(a), resolved(b));
    a != b && (a.starts_with(&b) || b.starts_with(&a))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_downloaded_runtime_gets_the_vc_dlls_from_the_app_folder() {
        let c = Manifest::compiled().get(crate::RUNTIME_ID).unwrap().clone();
        let root = crate::scratch_dir().join(format!("vc-copy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let layout = Layout::new(root.join("components"));
        let dir = layout.install_dir(&c).unwrap();
        fs::create_dir_all(&dir).unwrap();
        let app = root.join("app");
        let installed = crate::server_files::installed_dir(&c, &app).unwrap();
        fs::create_dir_all(&installed).unwrap();
        for dll in &c.requires_vc_runtime {
            fs::write(installed.join(dll), b"MZ vc").unwrap();
        }
        assert_eq!(copy_vc_runtime(&layout, &c, Some(&app)), 3);
        assert!(c.requires_vc_runtime.iter().all(|d| dir.join(d).is_file()));
        assert_eq!(copy_vc_runtime(&layout, &c, Some(&app)), 0, "already there");
        assert_eq!(copy_vc_runtime(&layout, &c, None), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_blocked_component_is_neither_used_nor_downloaded_and_mirrors_are_tried_after() {
        let _guard = crate::remote::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let text = r#"
schema = 1
[[component]]
id = "blocktest"
role = "embed"
name = "Search model"
version = "1"
file = "blocktest.gguf"
kind = "model"
size = 4
sha256 = "88d4266fd4e6338d13b845fcf289579d209c897823b9217da3e161936f031589"
license = "MIT"
urls = ["https://example.invalid/blocktest.gguf"]
"#;
        let manifest = Manifest::parse(text).unwrap();
        let root = crate::scratch_dir().join(format!("blocked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let layout = Layout::new(root.join("components"));
        let c = manifest.get("blocktest").unwrap().clone();
        fs::create_dir_all(layout.models_dir()).unwrap();
        fs::write(layout.file_path(&c), b"abcd").unwrap();
        write_sidecar(&layout, &c);
        let manager = Manager::new(manifest, root.join("components"), NetConfig::default());
        assert!(manager.is_ready("blocktest"));

        let mut mirrors = BTreeMap::new();
        mirrors.insert(
            "blocktest".to_string(),
            vec!["https://mirror.example/blocktest.gguf".to_string()],
        );
        crate::remote::set_policy(crate::remote::Policy {
            blocked: vec!["blocktest".into()],
            mirrors,
        });
        let state = manager.get("blocktest").unwrap();
        assert_eq!(state.status, "failed");
        assert_eq!(state.error_kind.as_deref(), Some("blocked"));
        assert!(!manager.is_ready("blocktest"));
        assert!(manager.ready_path("blocktest").is_none());
        assert_eq!(manager.start("blocktest").unwrap().status, "failed");
        assert!(
            manager.lock().queue.is_empty(),
            "a blocked row is never queued"
        );
        assert_eq!(
            target_for(&c, &layout).urls,
            vec![
                "https://example.invalid/blocktest.gguf".to_string(),
                "https://mirror.example/blocktest.gguf".to_string()
            ]
        );

        crate::remote::set_policy(crate::remote::Policy::default());
        assert!(manager.is_ready("blocktest"));
        assert_eq!(manager.get("blocktest").unwrap().status, "ready");
        assert_eq!(target_for(&c, &layout).urls.len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn nested_folders_are_detected_even_before_they_exist() {
        let root = crate::scratch_dir().join(format!("nested-{}", std::process::id()));
        fs::create_dir_all(root.join("components")).unwrap();
        let current = root.join("components");
        assert!(nested(&current, &current.join("models").join("moved")));
        assert!(nested(&current, &root));
        assert!(!nested(&current, &root.join("elsewhere")));
        assert!(!nested(&current, &current));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_tree_never_copies_the_destination_into_itself() {
        let root = crate::scratch_dir().join(format!("copy-into-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("a")).unwrap();
        fs::write(root.join("a").join("model.gguf"), b"m").unwrap();
        // The destination inside the source: a recursive copy would never end.
        copy_tree(&root, &root.join("a").join("inner")).unwrap();
        assert!(root
            .join("a")
            .join("inner")
            .join("a")
            .join("model.gguf")
            .is_file());
        assert!(!root
            .join("a")
            .join("inner")
            .join("a")
            .join("inner")
            .exists());
        let _ = fs::remove_dir_all(&root);
    }
}
