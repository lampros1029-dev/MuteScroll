//! Components panel commands: the pinned runtime and model downloads (`msd-components`).
//!
//! Progress is pushed to the UI as the `components://progress` event
//! (`msd_types::api::ComponentProgress`). Every command returns quickly; downloads run on the
//! manager's own thread. While a download runs, the app counts as busy (closing the window
//! hides it to the tray, headless mode does not exit).
//!
//! On a metered connection (plan 7.6) a download waits (`status: "waiting"`,
//! `error_kind: "metered"`) until `components_allow_metered` ("Download now") or an unmetered
//! connection; Settings' `ask_on_metered` turns the question off. `components_network` tells the
//! UI what the connection costs before anything downloads.

use msd_types::texts::{kind_text, texts};
use msd_types::Lang;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use msd_components::{Manager, Manifest, NetConfig, NetCost, ProxySetting, STARTER_ID};
use msd_types::api::{ComponentProgress, ComponentState, NetworkState};
use msd_types::paths;
use tauri::{AppHandle, Emitter, Manager as _};
use tauri_plugin_dialog::DialogExt;

use crate::headless::{self, BusyGuard};
use crate::setup::{
    change_settings, current_settings, data_root, models_dir_override, ui_lang, ui_texts,
    AppSettings, MAIN_WINDOW,
};

pub const PROGRESS_EVENT: &str = "components://progress";

static MANAGER: OnceLock<Arc<Manager>> = OnceLock::new();

/// The process-wide manager (also used by `system_probe` and the repair commands).
pub fn manager() -> &'static Arc<Manager> {
    MANAGER.get_or_init(|| {
        let root = data_root();
        let dir = paths::components_dir_in(root, models_dir_override().as_deref());
        let manager = Manager::new(Manifest::compiled(), dir, net_config());
        manager.set_cost_probe(Some(Arc::new(connection_cost)));
        // The app's own key, or a debug build's throw-away test key (testseam).
        manager.set_models_root_key(Some(crate::testseam::app_key()));
        manager
    })
}

/// What Windows says the connection costs (`INetworkCostManager`, no admin rights). A debug
/// build's test seam (`MSD_TEST_SEAMS`, `net_cost`) answers first.
pub fn connection_cost() -> NetCost {
    if let Some(cost) = crate::testseam::net_cost() {
        return cost;
    }
    msd_hw::net::connection_cost_flags()
        .map(NetCost::from_nlm_flags)
        .unwrap_or(NetCost::Unknown)
}

/// Proxy, download limit, offline mode and the metered-connection question from Settings.
pub fn net_config() -> NetConfig {
    NetConfig {
        ask_on_metered: crate::commands::settings::host_prefs().ask_on_metered,
        ..net_config_from(&current_settings())
    }
}

pub fn net_config_from(settings: &AppSettings) -> NetConfig {
    let proxy = match settings.proxy_mode.as_str() {
        "none" => ProxySetting::Off,
        "manual" => match settings
            .proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
        {
            Some(url) => ProxySetting::Manual(url.to_string()),
            None => ProxySetting::System,
        },
        _ => ProxySetting::System,
    };
    NetConfig {
        proxy,
        offline: settings.offline,
        bandwidth_limit_bps: settings.download_limit_bps.filter(|bps| *bps > 0),
        ..NetConfig::default()
    }
}

/// Rows a switch to offline mode pauses: everything that is fetching or in the queue. A file
/// nobody asked for also says `queued`; pausing it would make it download later.
pub fn rows_to_pause(rows: &[ComponentState], pending: &dyn Fn(&str) -> bool) -> Vec<String> {
    rows.iter()
        .filter(|row| row.status == "downloading" || (row.status == "queued" && pending(&row.id)))
        .map(|row| row.id.clone())
        .collect()
}

/// Rows that offline mode paused, so turning it off resumes exactly those.
static OFFLINE_PAUSED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Rows to start again when offline mode is turned off: the ones it paused, and the ones that
/// were resumed while it was on (they wait with the `offline` error).
pub fn rows_to_resume(rows: &[ComponentState], paused_by_offline: &[String]) -> Vec<String> {
    rows.iter()
        .filter(|row| {
            (row.status == "paused" && paused_by_offline.contains(&row.id))
                || (row.status == "waiting" && row.error_kind.as_deref() == Some("offline"))
        })
        .map(|row| row.id.clone())
        .collect()
}

/// After Settings changed the proxy, limit or offline mode. Downloads that start or resume from
/// now on use them; turning offline mode on pauses what is downloading, and turning it off
/// resumes what offline mode held. Does nothing before a download first used the manager.
pub fn refresh_net_with(went_offline: bool, went_online: bool) {
    let Some(manager) = MANAGER.get() else {
        return;
    };
    manager.set_net(net_config());
    let mut paused = OFFLINE_PAUSED.lock().unwrap_or_else(|e| e.into_inner());
    if went_offline {
        for id in rows_to_pause(&manager.list(), &|id| manager.is_pending(id)) {
            match manager.pause(&id) {
                Ok(_) => {
                    if !paused.contains(&id) {
                        paused.push(id);
                    }
                }
                Err(err) => tracing::warn!("download not paused for offline mode: {err}"),
            }
        }
    }
    if went_online {
        for id in rows_to_resume(&manager.list(), &paused) {
            if let Err(err) = manager.resume(&id) {
                tracing::warn!("download not resumed after offline mode: {err}");
            }
        }
        paused.clear();
    }
}

/// After Settings changed the runtime's own settings (group RT): background embedding on
/// battery, and the metered-connection question (turning it off starts what waited for it).
pub fn apply_host_prefs(
    before: &crate::commands::settings::HostPrefs,
    after: &crate::commands::settings::HostPrefs,
) {
    msd_runtime::host::set_embed_on_battery(after.embed_on_battery);
    if before.ask_on_metered != after.ask_on_metered {
        if let Some(manager) = MANAGER.get() {
            manager.set_net(net_config());
            if !after.ask_on_metered {
                manager.start_metered_rows();
            }
        }
    }
}

/// Connect the runtime's host protection to the app (idempotent): background embedding pauses
/// on battery through the engine's reason-aware pause (`PauseReason::Battery`), and the saved
/// "embed on battery" setting applies. The app calls this once at start, after the runtime
/// starts; the first components command calls it too.
pub fn install_runtime_hooks() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        msd_runtime::host::set_embed_on_battery(
            crate::commands::settings::host_prefs().embed_on_battery,
        );
        msd_runtime::host::set_battery_pause_hook(Some(Arc::new(|pause: bool| {
            let engine = crate::setup::engine();
            let Ok(engine) = engine.lock() else {
                return;
            };
            if pause {
                engine.pause_embedding(msd_engine::PauseReason::Battery);
                tracing::info!("background embedding paused: on battery");
            } else {
                engine.resume_embedding(msd_engine::PauseReason::Battery);
                tracing::info!("background embedding resumed: on AC power");
            }
        })));
    });
}

/// A native folder picker (the webview has no dialog API). `None` when the person cancels.
fn pick_folder(app: &AppHandle, title: &str) -> Option<PathBuf> {
    let mut dialog = app.dialog().file().set_title(title);
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        dialog = dialog.set_parent(&window);
    }
    dialog.blocking_pick_folder()?.into_path().ok()
}

/// A native file picker for a model (`.gguf`) or the runtime (`.zip`).
fn pick_component_file(app: &AppHandle) -> Option<PathBuf> {
    let own = ui_texts();
    let mut dialog = app
        .dialog()
        .file()
        .set_title(own.choose_model_file)
        .add_filter(own.model_file_filter, &["gguf", "zip"]);
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        dialog = dialog.set_parent(&window);
    }
    dialog.blocking_pick_file()?.into_path().ok()
}

fn busy_slot() -> &'static Mutex<Option<BusyGuard>> {
    static BUSY: OnceLock<Mutex<Option<BusyGuard>>> = OnceLock::new();
    BUSY.get_or_init(|| Mutex::new(None))
}

/// Connect the manager to this app window once: progress events plus the busy guard.
fn attach(app: &AppHandle) -> &'static Arc<Manager> {
    static ATTACHED: OnceLock<()> = OnceLock::new();
    let manager = manager();
    install_runtime_hooks();
    ATTACHED.get_or_init(|| {
        let app = app.clone();
        manager.set_listener(Some(Arc::new(move |event: &ComponentProgress| {
            // What is really in the queue counts, not the row's text: a file that was removed
            // or never asked for says "queued" as well.
            if let Ok(mut guard) = busy_slot().lock() {
                if !manager.is_busy() {
                    *guard = None;
                } else if guard.is_none() {
                    *guard = Some(headless::begin("download"));
                }
            }
            let _ = app.emit(PROGRESS_EVENT, event.clone());
        })));
    });
    manager
}

/// What this PC can run.
#[derive(Clone, Copy, Debug, Default)]
struct PcLimits {
    /// Search only for now: no answers were asked for, or none are possible.
    search_only: bool,
    /// Too little memory for any answer model, whatever the person chooses.
    no_answers: bool,
}

/// The rows this PC can use. A search-only PC never runs the ranking model, and a PC with too
/// little memory never runs an answer model, so they are not offered there. A copy that is on the
/// disk stays listed, so it can be removed; an answer model says why it does not run.
fn usable_rows(rows: Vec<ComponentState>, pc: &dyn Fn() -> PcLimits) -> Vec<ComponentState> {
    let mut kept = Vec::with_capacity(rows.len());
    for mut row in rows {
        let unused = match row.role.as_deref() {
            Some("rerank") => pc().search_only,
            Some("chat") => pc().no_answers,
            _ => false,
        };
        if unused && row.received.unwrap_or(0) == 0 {
            continue;
        }
        if unused && row.role.as_deref() == Some("chat") {
            row.error_kind = Some("pc_too_small".into());
        }
        kept.push(row);
    }
    kept
}

/// The rules of `msd_hw::tier`: the memory and the processor are read once, and whether an old
/// processor was asked to answer shows on the disk.
fn pc_limits() -> PcLimits {
    static PC: OnceLock<(bool, bool)> = OnceLock::new();
    let (possible, avx2) = *PC.get_or_init(|| {
        let hw = msd_hw::probe();
        (msd_hw::tier::answers_possible(&hw), hw.avx2)
    });
    PcLimits {
        search_only: !possible || (!avx2 && !manager().is_ready(STARTER_ID)),
        no_answers: !possible,
    }
}

/// Whether this PC has the memory for an answer model at all.
pub(crate) fn answers_possible() -> bool {
    !pc_limits().no_answers
}

const PC_TOO_SMALL: &str = "This PC has too little memory for an answer model.";

/// What "download everything" fetches: a leftover part of an answer model is not finished on a
/// PC that can never run it.
fn wanted(rows: Vec<ComponentState>, pc: &dyn Fn() -> PcLimits) -> Vec<String> {
    usable_rows(rows, pc)
        .into_iter()
        .filter(|row| row.error_kind.as_deref() != Some("pc_too_small"))
        .map(|row| row.id)
        .collect()
}

/// Refuses the download of an answer model on a PC with too little memory for any.
fn allowed(manager: &Manager, id: &str, pc: &dyn Fn() -> PcLimits) -> Result<(), String> {
    let chat = || {
        manager
            .get(id)
            .is_ok_and(|row| row.role.as_deref() == Some("chat"))
    };
    if pc().no_answers && chat() {
        return Err(PC_TOO_SMALL.into());
    }
    Ok(())
}

/// The panel's rows: keyword search, then the components this PC can use.
fn panel_rows(components: Vec<ComponentState>) -> Vec<ComponentState> {
    let mut rows = vec![search_row()];
    rows.extend(usable_rows(components, &pc_limits));
    mark_queue(&mut rows, &|id| manager().is_pending(id));
    rows
}

/// Says on every row whether it is in the queue: the text `queued` alone does not tell.
fn mark_queue(rows: &mut [ComponentState], pending: &dyn Fn(&str) -> bool) {
    for row in rows {
        row.in_queue = Some(pending(&row.id));
    }
}

/// The built-in keyword search row: always ready, nothing to download.
fn search_row() -> ComponentState {
    ComponentState {
        id: "search".into(),
        status: "ready".into(),
        progress: Some(100),
        received: Some(1),
        total: Some(1),
        name: Some("Keyword search".into()),
        purpose: Some("Finds exact words in your transcripts. Works right away.".into()),
        role: Some("search".into()),
        version: None,
        model_name: None,
        license: None,
        source_host: None,
        speed_bps: None,
        eta_secs: None,
        error: None,
        folder: None,
        error_kind: None,
        url: None,
        in_queue: None,
    }
}

fn pick(id: Option<String>) -> String {
    id.filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| STARTER_ID.to_string())
}

#[tauri::command(async)]
pub fn components_list(app: AppHandle) -> Result<Vec<ComponentState>, String> {
    Ok(panel_rows(attach(&app).list()))
}

/// Start (or queue) one download. Without an id, every component that is not ready is queued
/// (runtime first) and the answer-model row is returned.
#[tauri::command(async)]
pub fn components_start(app: AppHandle, id: Option<String>) -> Result<ComponentState, String> {
    let manager = attach(&app);
    manager.set_net(net_config());
    match id.filter(|s| !s.trim().is_empty()) {
        Some(id) if id == "search" => Ok(search_row()),
        Some(id) => {
            allowed(manager, &id, &pc_limits)?;
            manager.start(&id)
        }
        None => {
            for id in wanted(manager.list(), &pc_limits) {
                let _ = manager.start(&id);
            }
            manager.get(STARTER_ID)
        }
    }
}

#[tauri::command(async)]
pub fn components_pause(app: AppHandle, id: Option<String>) -> Result<ComponentState, String> {
    let id = pick(id);
    if id == "search" {
        return Ok(search_row());
    }
    attach(&app).pause(&id)
}

/// "Pause all": what downloads and what waits in the queue, so nothing starts in its place.
#[tauri::command(async)]
pub fn components_pause_all(app: AppHandle) -> Result<Vec<ComponentState>, String> {
    Ok(panel_rows(attach(&app).pause_all()))
}

#[tauri::command(async)]
pub fn components_resume(app: AppHandle, id: Option<String>) -> Result<ComponentState, String> {
    let id = pick(id);
    if id == "search" {
        return Ok(search_row());
    }
    let manager = attach(&app);
    manager.set_net(net_config());
    allowed(manager, &id, &pc_limits)?;
    manager.resume(&id)
}

#[tauri::command(async)]
pub fn components_cancel(app: AppHandle, id: Option<String>) -> Result<ComponentState, String> {
    let id = pick(id);
    if id == "search" {
        return Ok(search_row());
    }
    attach(&app).cancel(&id)
}

/// "Download now" on a metered connection: downloads may use it until the connection is
/// unmetered again (or the app restarts). Starts every row that waited for that.
#[tauri::command(async)]
pub fn components_allow_metered(app: AppHandle) -> Result<Vec<ComponentState>, String> {
    let manager = attach(&app);
    manager.set_net(net_config());
    Ok(panel_rows(manager.allow_metered()))
}

/// What the connection costs now, before anything downloads (the onboarding card and the
/// Components panel say so on a metered connection).
#[tauri::command(async)]
pub fn components_network(app: AppHandle) -> Result<NetworkState, String> {
    let manager = attach(&app);
    Ok(network_state(
        manager.connection_cost(),
        net_config().ask_on_metered,
        manager.metered_allowed(),
    ))
}

pub fn network_state(cost: NetCost, ask_on_metered: bool, metered_allowed: bool) -> NetworkState {
    NetworkState {
        cost: cost.key().to_string(),
        ask_on_metered,
        metered_allowed,
        downloads_wait: cost == NetCost::Metered && ask_on_metered && !metered_allowed,
    }
}

/// Re-hash a downloaded file against its pinned SHA-256 (several seconds per GB).
#[tauri::command(async)]
pub fn components_verify(app: AppHandle, id: Option<String>) -> Result<ComponentState, String> {
    let id = pick(id);
    if id == "search" {
        return Ok(search_row());
    }
    attach(&app).verify(&id)
}

/// Delete a downloaded component (frees its space). The answer engine stops first so Windows
/// releases the files.
#[tauri::command(async)]
pub fn components_remove(app: AppHandle, id: Option<String>) -> Result<ComponentState, String> {
    let id = pick(id);
    if id == "search" {
        return Ok(search_row());
    }
    let manager = attach(&app);
    msd_runtime::shutdown();
    let result = manager.remove(&id);
    restart_runtime();
    result
}

/// Move every component to `dir` (for example another drive) and remember it in Settings.
/// Without `dir` a native folder picker asks where; cancelling returns the row unchanged.
#[tauri::command(async)]
pub fn components_move(
    app: AppHandle,
    id: Option<String>,
    dir: Option<String>,
) -> Result<ComponentState, String> {
    let manager = attach(&app);
    let target = match dir.filter(|d| !d.trim().is_empty()) {
        Some(dir) => PathBuf::from(dir.trim()),
        None => match pick_folder(&app, ui_texts().choose_models_folder) {
            Some(folder) => folder,
            None => return row(manager, pick(id)),
        },
    };
    check_move_target(&target, ui_lang())?;
    check_not_nested(&manager.layout().root, &target, ui_lang())?;
    msd_runtime::shutdown();
    let moved = manager.move_to(&target);
    let mut saved = true;
    if moved.is_ok() {
        (_, _, saved) = change_settings(|current| {
            Ok(AppSettings {
                models_dir: Some(target.display().to_string()),
                ..current.clone()
            })
        })?;
    }
    restart_runtime();
    moved?;
    if !saved {
        // The files are in the new folder and work until the app closes. The next start looks
        // in the old one, so this must not pass for done.
        return Err(kind_text(texts(ui_lang()).library_errors, "save_failed").to_string());
    }
    row(manager, pick(id))
}

/// Use a model or runtime file the user already has. Accepted only if its SHA-256 matches the
/// compiled-in manifest.
#[tauri::command(async)]
pub fn components_import_file(
    app: AppHandle,
    id: Option<String>,
    path: Option<String>,
) -> Result<ComponentState, String> {
    let id = pick(id);
    if id == "search" {
        return Ok(search_row());
    }
    let manager = attach(&app);
    let path = match path.filter(|p| !p.trim().is_empty()) {
        Some(path) => PathBuf::from(path.trim()),
        None => match pick_component_file(&app) {
            Some(path) => path,
            None => return row(manager, id),
        },
    };
    manager.import_file(&id, &path)
}

/// A models folder must be an absolute folder on this PC, not OneDrive or a network drive.
pub fn check_move_target(target: &std::path::Path, lang: Lang) -> Result<(), String> {
    if !target.is_absolute() {
        return Err(texts(lang).folder_not_local.into());
    }
    crate::commands::settings::validate_models_dir(&target.to_string_lossy(), lang).map(|_| ())
}

/// A move target inside the current models folder (or around it) would copy a folder into
/// itself; the manager refuses it too, this says so in the app's language.
pub fn check_not_nested(
    current: &std::path::Path,
    target: &std::path::Path,
    lang: Lang,
) -> Result<(), String> {
    let (a, b) = (
        msd_components::manager::resolved(current),
        msd_components::manager::resolved(target),
    );
    if a != b && (a.starts_with(&b) || b.starts_with(&a)) {
        return Err(texts(lang).folder_inside_models.into());
    }
    Ok(())
}

fn row(manager: &Arc<Manager>, id: String) -> Result<ComponentState, String> {
    if id == "search" {
        Ok(search_row())
    } else {
        manager.get(&id)
    }
}

/// Start the runtime again with the current components folder (after remove or move).
pub fn restart_runtime() {
    let root = data_root();
    let dir = paths::components_dir_in(root, models_dir_override().as_deref());
    msd_runtime::announce_start();
    if let Err(err) = msd_runtime::start_models_in(root, &dir) {
        tracing::warn!("model servers not restarted: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_config_carries_the_limit_offline_mode_and_proxy() {
        let plain = net_config_from(&AppSettings::default());
        assert!(!plain.offline);
        assert_eq!(plain.bandwidth_limit_bps, None);
        assert_eq!(plain.proxy, ProxySetting::System);
        let set = net_config_from(&AppSettings {
            offline: true,
            download_limit_bps: Some(512 * 1024),
            proxy_mode: "manual".into(),
            proxy_url: Some(" http://proxy.local:3128 ".into()),
            ..AppSettings::default()
        });
        assert!(set.offline);
        assert_eq!(set.bandwidth_limit_bps, Some(512 * 1024));
        assert_eq!(
            set.proxy,
            ProxySetting::Manual("http://proxy.local:3128".into())
        );
        let none = net_config_from(&AppSettings {
            proxy_mode: "none".into(),
            download_limit_bps: Some(0),
            ..AppSettings::default()
        });
        assert_eq!(none.proxy, ProxySetting::Off);
        assert_eq!(none.bandwidth_limit_bps, None);
    }

    #[test]
    fn offline_pauses_only_running_downloads() {
        let row = |id: &str, status: &str| ComponentState {
            id: id.into(),
            status: status.into(),
            ..search_row()
        };
        let rows = [
            row("runtime", "ready"),
            row("embed", "downloading"),
            row("chat", "queued"),
            row("other", "verifying"),
            row("paused", "paused"),
            // Never asked for: offline mode must not make it start later.
            row("rerank", "queued"),
        ];
        assert_eq!(
            rows_to_pause(&rows, &|id| id == "embed" || id == "chat"),
            vec!["embed", "chat"]
        );
    }

    #[test]
    fn a_row_says_whether_its_file_was_asked_for() {
        let row = |id: &str| ComponentState {
            id: id.into(),
            status: "queued".into(),
            ..search_row()
        };
        let mut rows = vec![row("embed"), row("answers")];
        mark_queue(&mut rows, &|id| id == "embed");
        let marks: Vec<_> = rows.iter().map(|r| r.in_queue).collect();
        assert_eq!(marks, vec![Some(true), Some(false)]);
    }

    #[test]
    fn a_search_only_pc_is_not_offered_the_ranking_model() {
        let row = |id: &str, role: &str, received: u64| ComponentState {
            id: id.into(),
            role: Some(role.into()),
            status: if received > 0 { "ready" } else { "queued" }.into(),
            received: Some(received),
            ..search_row()
        };
        let ids = |rows: Vec<ComponentState>, search_only: bool| -> Vec<String> {
            let pc = PcLimits {
                search_only,
                no_answers: false,
            };
            usable_rows(rows, &|| pc)
                .into_iter()
                .map(|r| r.id)
                .collect()
        };
        let rows =
            |received: u64| vec![row("embed", "embed", 0), row("rerank", "rerank", received)];
        assert_eq!(ids(rows(0), false), vec!["embed", "rerank"]);
        assert_eq!(
            ids(rows(0), true),
            vec!["embed"],
            "it would never be used there"
        );
        // A copy that is on the disk stays listed, so it can be removed.
        assert_eq!(ids(rows(9), true), vec!["embed", "rerank"]);
    }

    #[test]
    fn a_pc_with_too_little_memory_is_not_offered_an_answer_model() {
        let row = |id: &str, role: &str, received: u64| ComponentState {
            id: id.into(),
            role: Some(role.into()),
            status: if received > 0 { "ready" } else { "queued" }.into(),
            received: Some(received),
            ..search_row()
        };
        let list = |no_answers: bool, received: u64| {
            let pc = PcLimits {
                search_only: true,
                no_answers,
            };
            usable_rows(
                vec![row("embed", "embed", 0), row("answers", "chat", received)],
                &|| pc,
            )
        };
        assert_eq!(list(true, 0).len(), 1, "1.3 GB that would never be used");
        // An old processor may still be asked to answer, slowly.
        assert_eq!(list(false, 0).len(), 2);
        assert_eq!(list(false, 9)[1].error_kind, None);
        // A copy that is on the disk can be removed, and says why it does not run.
        assert_eq!(list(true, 9)[1].error_kind.as_deref(), Some("pc_too_small"));
        // Nothing finishes a leftover part of it there.
        let fetched = |no_answers: bool| {
            let pc = PcLimits {
                search_only: true,
                no_answers,
            };
            wanted(
                vec![row("embed", "embed", 0), row("answers", "chat", 9)],
                &|| pc,
            )
        };
        assert_eq!(fetched(true), vec!["embed"]);
        assert_eq!(fetched(false), vec!["embed", "answers"]);
    }

    #[test]
    fn turning_offline_mode_off_resumes_only_what_it_held() {
        let row = |id: &str, status: &str, kind: Option<&str>| ComponentState {
            id: id.into(),
            status: status.into(),
            error_kind: kind.map(str::to_string),
            ..search_row()
        };
        let rows = [
            row("embed", "paused", None),
            row("chat", "paused", None),
            row("runtime", "waiting", Some("offline")),
            row("other", "waiting", Some("network")),
            row("done", "ready", None),
        ];
        // The person paused "chat" themselves; offline mode paused "embed".
        assert_eq!(
            rows_to_resume(&rows, &["embed".to_string()]),
            vec!["embed", "runtime"]
        );
    }

    #[test]
    fn move_targets_stay_on_this_pc() {
        assert!(check_move_target(std::path::Path::new("models"), Lang::En)
            .unwrap_err()
            .contains("this PC"));
        assert!(
            check_move_target(std::path::Path::new(r"\\nas\models"), Lang::En)
                .unwrap_err()
                .contains("network")
        );
        assert!(
            check_move_target(std::path::Path::new(r"C:\Users\x\OneDrive\m"), Lang::El).is_err()
        );
        assert!(
            check_move_target(std::path::Path::new(r"D:\msd-tmp\shell\models"), Lang::En).is_ok()
        );
        let current = std::path::Path::new(r"D:\msd-tmp\final\components");
        assert!(
            check_not_nested(current, &current.join("models").join("moved"), Lang::El)
                .unwrap_err()
                .contains("έξω")
        );
        assert!(
            check_not_nested(current, std::path::Path::new(r"D:\msd-tmp\final"), Lang::En).is_err()
        );
        assert!(check_not_nested(current, std::path::Path::new(r"E:\models"), Lang::En).is_ok());
    }

    #[test]
    fn network_state_says_when_downloads_wait() {
        let metered = network_state(NetCost::Metered, true, false);
        assert_eq!(metered.cost, "metered");
        assert!(metered.downloads_wait);
        assert!(!network_state(NetCost::Metered, true, true).downloads_wait);
        assert!(!network_state(NetCost::Metered, false, false).downloads_wait);
        assert!(!network_state(NetCost::Unmetered, true, false).downloads_wait);
        assert_eq!(network_state(NetCost::Unknown, true, false).cost, "unknown");
        // Reading the real connection never fails.
        let _ = connection_cost();
        // The setting's default asks.
        assert!(NetConfig::default().ask_on_metered);
    }

    #[test]
    fn search_row_is_always_ready() {
        let row = search_row();
        assert_eq!(row.status, "ready");
        assert_eq!(row.progress, Some(100));
        assert_eq!(pick(None), STARTER_ID);
        assert_eq!(pick(Some(" ".into())), STARTER_ID);
        assert_eq!(pick(Some("embed".into())), "embed");
    }
}
