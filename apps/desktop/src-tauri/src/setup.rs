//! App setup (lane L5): data root, logging, crash file, safe mode, engine, models, MCP host,
//! windows, tray, single instance, deep links, headless idle exit and scheduled backups.
//!
//! Commands reach the process-wide state through the functions here (`engine()`, `catalog()`,
//! `current_settings()`), so `main.rs` stays a plain list of commands.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use msd_diag::LogGuard;
use msd_engine::Engine;
use msd_index::CatalogStore;
use msd_types::paths;
use serde::{Deserialize, Serialize};
use tauri::webview::PageLoadEvent;
use tauri::{
    App, AppHandle, Emitter, Manager, RunEvent, WebviewWindowBuilder, Window, WindowEvent,
};

use crate::{headless, safemode, tray, update};

pub const MAIN_WINDOW: &str = "main";
pub const NAVIGATE_EVENT: &str = "app://navigate";
/// Sent to a running page when the app is opened for one screen (payload: the screen id).
pub const SCREEN_EVENT: &str = "app://screen";
/// The screen where "Allow «X» to search your libraries?" is answered.
pub const CONNECT_SCREEN: &str = "connect";
/// Notification id of "«X» asked to search your libraries" (a click opens Connect).
pub const APPROVAL_NOTIFICATION_ID: i32 = 4_201;
/// One approval notification per assistant in this many seconds.
const APPROVAL_NOTICE_EVERY_SECS: u64 = 10 * 60;
/// Page colours before the first paint (ULTRAPLAN 6.1), the same as `--color-background-body`.
pub const LIGHT_BACKGROUND: (u8, u8, u8) = (0xf6, 0xf2, 0xea);
pub const DARK_BACKGROUND: (u8, u8, u8) = (0x14, 0x13, 0x0f);
pub const DEEP_LINK_SCHEME: &str = "mutescroll-desktop";
/// Read by the runtime (lane L2): the chat model does not load while this is `1`.
pub const HEADLESS_ENV: &str = "MSD_HEADLESS";
/// Seconds a start must survive before it counts as good for the safe-mode counter.
const STARTED_AFTER_SECS: u64 = 15;

static DATA_ROOT: OnceLock<PathBuf> = OnceLock::new();
static ENGINE: OnceLock<Mutex<Engine>> = OnceLock::new();
static SETTINGS: OnceLock<Mutex<AppSettings>> = OnceLock::new();
static CATALOG: OnceLock<Option<Mutex<CatalogStore>>> = OnceLock::new();
static APP: OnceLock<AppHandle> = OnceLock::new();
static MODE: OnceLock<Mode> = OnceLock::new();
static PENDING_NAV: Mutex<Option<Navigation>> = Mutex::new(None);
static PENDING_SCREEN: Mutex<Option<String>> = Mutex::new(None);
/// Assistant name → when its approval notification was last shown (Unix seconds).
static APPROVAL_NOTICES: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());
static STARTED: AtomicBool = AtomicBool::new(false);
static CLOSE_NOTICE_SHOWN: AtomicBool = AtomicBool::new(false);
/// The window was closed while work ran and only hid itself; it finishes closing afterwards.
static HIDDEN_FOR_WORK: AtomicBool = AtomicBool::new(false);
static LOG_GUARD: Mutex<Option<LogGuard>> = Mutex::new(None);

/// How this process was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Mode {
    /// Started by the MCP bridge with `--headless` (no window until the user opens one).
    pub headless: bool,
    pub safe_mode: bool,
}

/// Navigation-only deep link: `mutescroll-desktop://open?transcript=<id>&t=<seconds>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Navigation {
    pub transcript: String,
    pub t: u64,
}

/// Parsed command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    pub headless: bool,
    pub safe_mode_flag: bool,
    pub quit_running: bool,
    pub navigation: Option<Navigation>,
}

impl Launch {
    pub fn from_args(args: &[String]) -> Self {
        Self {
            headless: headless::is_headless(args),
            safe_mode_flag: safemode::requested(args),
            quit_running: args.iter().any(|arg| arg == "--quit-running"),
            navigation: args.iter().skip(1).find_map(|arg| parse_deep_link(arg)),
        }
    }
}

/// Validate a deep link. Only `open` with a safe transcript id and whole seconds is accepted;
/// links can only navigate, never import, delete or change anything.
pub fn parse_deep_link(raw: &str) -> Option<Navigation> {
    let raw = raw.trim();
    if raw.len() > 512 {
        return None;
    }
    let url = tauri::Url::parse(raw).ok()?;
    if url.scheme() != DEEP_LINK_SCHEME || url.host_str() != Some("open") {
        return None;
    }
    if !(url.path().is_empty() || url.path() == "/") {
        return None;
    }
    let mut transcript = None;
    let mut t = 0u64;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "transcript" => {
                let ok = !value.is_empty()
                    && value.len() <= 64
                    && value
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
                if !ok {
                    return None;
                }
                transcript = Some(value.into_owned());
            }
            "t" => {
                if value.is_empty() || value.len() > 7 || !value.chars().all(|c| c.is_ascii_digit())
                {
                    return None;
                }
                t = value.parse().ok()?;
            }
            _ => return None,
        }
    }
    Some(Navigation {
        transcript: transcript?,
        t,
    })
}

// ---------------------------------------------------------------- shared state

/// Data root (`MSD_DATA_ROOT`, else `%LOCALAPPDATA%\MuteScrollDesktop`).
pub fn data_root() -> &'static Path {
    DATA_ROOT.get_or_init(|| {
        // Unit tests never touch the real `%LOCALAPPDATA%\MuteScrollDesktop`.
        if cfg!(test) && std::env::var_os("MSD_DATA_ROOT").is_none() {
            return std::env::temp_dir().join("msd-app-tests");
        }
        paths::data_root()
    })
}

/// `DATA_ROOT\state` (startup journal, hardware cache).
pub fn state_dir() -> PathBuf {
    data_root().join("state")
}

pub fn mode() -> Mode {
    MODE.get().copied().unwrap_or(Mode {
        headless: false,
        safe_mode: false,
    })
}

pub fn app_handle() -> Option<&'static AppHandle> {
    APP.get()
}

pub fn engine() -> &'static Mutex<Engine> {
    ENGINE.get_or_init(|| {
        let root = data_root();
        match Engine::open(root) {
            Ok(engine) => {
                tracing::info!(transcripts = engine.transcript_count(), "library opened");
                Mutex::new(engine)
            }
            Err(err) => {
                tracing::error!("library could not open, using a temporary one: {err}");
                Mutex::new(Engine::new())
            }
        }
    })
}

pub fn catalog() -> Option<&'static Mutex<CatalogStore>> {
    CATALOG
        .get_or_init(
            || match CatalogStore::open(paths::catalog_db(data_root())) {
                Ok(store) => Some(Mutex::new(store)),
                Err(err) => {
                    tracing::error!("catalog could not open: {err}");
                    None
                }
            },
        )
        .as_ref()
}

/// Settings stored in `catalog.sqlite` (one key each).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    /// `system`, `light` or `dark`.
    pub theme: String,
    /// `en` or `el`.
    pub language: String,
    /// `starter`, `larger`, or a model id picked under Advanced.
    pub model: String,
    pub advanced: bool,
    /// `system`, `none` or `manual`.
    pub proxy_mode: String,
    pub proxy_url: Option<String>,
    /// Folder the user moved models to (`None`: `DATA_ROOT\components`).
    pub models_dir: Option<String>,
    /// `off`, `weekly` or `monthly`.
    pub backup_schedule: String,
    pub backup_folder: Option<String>,
    /// Unix milliseconds of the last successful backup.
    pub backup_last_at: Option<u64>,
    /// Download speed cap in bytes per second (`None`: no cap).
    #[serde(default)]
    pub download_limit_bps: Option<u64>,
    /// Offline mode: no downloads start and no update check runs.
    #[serde(default)]
    pub offline: bool,
    /// The first-run walkthrough was finished or skipped.
    #[serde(default)]
    pub onboarded: bool,
    /// The walkthrough step to come back to (0 is the first).
    #[serde(default)]
    pub onboarding_step: u8,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: "system".to_string(),
            language: "en".to_string(),
            model: "starter".to_string(),
            advanced: false,
            proxy_mode: "system".to_string(),
            proxy_url: None,
            models_dir: None,
            backup_schedule: "off".to_string(),
            backup_folder: None,
            backup_last_at: None,
            download_limit_bps: None,
            offline: false,
            onboarded: false,
            onboarding_step: 0,
        }
    }
}

impl AppSettings {
    fn from_store(store: &CatalogStore) -> Self {
        let mut next = Self::default();
        let get = |key: &str| store.setting(key).ok().flatten().filter(|v| !v.is_empty());
        if let Some(v) = get("theme") {
            next.theme = v;
        }
        if let Some(v) = get("language") {
            next.language = v;
        }
        if let Some(v) = get("model") {
            next.model = v;
        }
        next.advanced = get("advanced").is_some_and(|v| v == "true");
        if let Some(v) = get("proxy_mode") {
            next.proxy_mode = v;
        }
        next.proxy_url = get("proxy_url");
        next.models_dir = get("models_dir");
        if let Some(v) = get("backup_schedule") {
            next.backup_schedule = v;
        }
        next.backup_folder = get("backup_folder");
        next.backup_last_at = get("backup_last_at").and_then(|v| v.parse().ok());
        next.download_limit_bps = get("download_limit_bps")
            .and_then(|v| v.parse().ok())
            .filter(|bps: &u64| *bps > 0);
        next.offline = get("offline").is_some_and(|v| v == "true");
        next.onboarded = get("onboarded").is_some_and(|v| v == "true");
        next.onboarding_step = get("onboarding_step")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        next
    }

    fn write_to(&self, store: &CatalogStore) -> Result<(), String> {
        let pairs: [(&str, String); 14] = [
            ("theme", self.theme.clone()),
            ("language", self.language.clone()),
            ("model", self.model.clone()),
            ("advanced", self.advanced.to_string()),
            ("proxy_mode", self.proxy_mode.clone()),
            ("proxy_url", self.proxy_url.clone().unwrap_or_default()),
            ("models_dir", self.models_dir.clone().unwrap_or_default()),
            ("backup_schedule", self.backup_schedule.clone()),
            (
                "backup_folder",
                self.backup_folder.clone().unwrap_or_default(),
            ),
            (
                "backup_last_at",
                self.backup_last_at
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            ),
            (
                "download_limit_bps",
                self.download_limit_bps
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            ),
            ("offline", self.offline.to_string()),
            ("onboarded", self.onboarded.to_string()),
            ("onboarding_step", self.onboarding_step.to_string()),
        ];
        for (key, value) in pairs {
            store.set_setting(key, &value)?;
        }
        Ok(())
    }
}

pub fn settings() -> &'static Mutex<AppSettings> {
    SETTINGS.get_or_init(|| Mutex::new(load_settings()))
}

/// A copy of the current settings (for the runtime proxy, models folder, language).
pub fn current_settings() -> AppSettings {
    settings()
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default()
}

fn load_settings() -> AppSettings {
    catalog()
        .and_then(|store| {
            store
                .lock()
                .ok()
                .map(|guard| AppSettings::from_store(&guard))
        })
        .unwrap_or_default()
}

/// Re-read settings from the catalog (after a restore replaced it).
pub fn reload_settings() {
    let fresh = load_settings();
    if let Ok(mut guard) = settings().lock() {
        *guard = fresh;
    }
}

pub fn persist_settings(next: &AppSettings) -> Result<(), String> {
    let store = catalog().ok_or_else(|| "Settings could not be saved on this PC.".to_string())?;
    let guard = store
        .lock()
        .map_err(|_| "Settings are busy. Try again.".to_string())?;
    next.write_to(&guard)
}

/// Folder the user moved models to, for `paths::components_dir_in`.
pub fn models_dir_override() -> Option<PathBuf> {
    current_settings().models_dir.map(PathBuf::from)
}

// ---------------------------------------------------------------- startup

/// Before Tauri starts: logging and the crash-file panic hook. A second launch runs this too
/// (it then hands its arguments to the running copy and exits), so nothing here may count
/// as a start.
pub fn boot(_launch: &Launch) {
    let root = data_root();
    let _ = std::fs::create_dir_all(root);
    let logs = paths::logs_dir(root);
    match msd_diag::init_logging(&logs, false) {
        Ok(guard) => {
            if let Ok(mut slot) = LOG_GUARD.lock() {
                *slot = Some(guard);
            }
        }
        Err(err) => eprintln!("MuteScroll Desktop: logging is off: {err}"),
    }
    msd_diag::install_panic_hook(logs, env!("CARGO_PKG_VERSION").to_string());
}

/// Safe-mode decision for the one running copy (called from `on_setup`, after the
/// single-instance check).
fn decide_mode(launch: &Launch) -> Mode {
    // `--safe-mode`, the safe-mode shortcut, or Shift held at launch (a person, not the bridge).
    let asked = launch.safe_mode_flag || (!launch.headless && msd_diag::shift_held());
    let decision = msd_diag::begin_startup(&state_dir(), asked);
    let mode = Mode {
        headless: launch.headless,
        safe_mode: decision.safe_mode,
    };
    let _ = MODE.set(mode);
    if mode.safe_mode {
        std::env::set_var(safemode::SAFE_MODE_ENV, "1");
    }
    if mode.headless {
        std::env::set_var(HEADLESS_ENV, "1");
    }
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        headless = mode.headless,
        safe_mode = mode.safe_mode,
        failed_recent = decision.failed_recent,
        "MuteScroll Desktop starting"
    );
    mode
}

/// Tauri `setup` hook.
pub fn on_setup(app: &mut App, launch: Launch) -> Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    let _ = APP.set(handle.clone());
    if launch.quit_running {
        // Nothing else was running (otherwise the single-instance plugin forwarded the flag).
        handle.exit(0);
        return Ok(());
    }
    let mode = decide_mode(&launch);
    if let Some(nav) = launch.navigation.clone() {
        set_pending_navigation(nav);
    }
    let language = current_settings().language;
    if let Err(err) = tray::create(&handle, mode.headless, &language) {
        tracing::warn!("tray icon not created: {err}");
    }
    register_notification_clicks(&handle);
    if !mode.headless {
        create_main_window(&handle)?;
        if mode.safe_mode {
            notify(&handle, safemode::banner(&language));
        }
    }
    update::register(&handle, mode.safe_mode, current_settings().offline);

    std::thread::Builder::new()
        .name("msd-startup".into())
        .spawn(start_services)?;

    let state = state_dir();
    std::thread::Builder::new()
        .name("msd-started".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(STARTED_AFTER_SECS));
            msd_diag::mark_started(&state);
            STARTED.store(true, Ordering::SeqCst);
            tracing::info!("start counted as good");
        })?;

    if mode.headless {
        let idle_handle = handle.clone();
        std::thread::Builder::new()
            .name("msd-idle".into())
            .spawn(move || idle_watch(idle_handle))?;
    }
    let tray_handle = handle.clone();
    std::thread::Builder::new()
        .name("msd-tray-watch".into())
        .spawn(move || hidden_close_watch(tray_handle))?;

    std::thread::Builder::new()
        .name("msd-backup-schedule".into())
        .spawn(|| {
            std::thread::sleep(Duration::from_secs(120));
            loop {
                crate::commands::backup::run_scheduled_if_due();
                std::thread::sleep(Duration::from_secs(3600));
            }
        })?;
    Ok(())
}

/// MCP pipe first (the bridge waits for it), then the library, then the models.
fn start_services() {
    let root = data_root().to_path_buf();
    match services::start_pipe() {
        Ok(()) => tracing::info!("assistant pipe ready"),
        Err(err) => tracing::warn!("assistant pipe not started: {err}"),
    }
    if let Ok(guard) = engine().lock() {
        if mode().safe_mode {
            // Safe mode: no background embedding (plan 7.7); keyword search keeps working.
            guard.pause_embedding(true);
            tracing::info!("safe mode: background embedding paused");
        }
    }
    match services::start_models(&root) {
        Ok(()) => tracing::info!("model servers starting"),
        Err(err) => tracing::warn!("model servers not started: {err}"),
    }
}

/// The startup contract with lanes L2 and L4 (see `docs/desktop/LANES-2026-12-23.md`).
#[cfg(feature = "services")]
mod services {
    pub fn start_pipe() -> Result<(), String> {
        crate::mcp_host::start()
    }
    pub fn stop_pipe() {
        crate::mcp_host::stop();
    }
    pub fn start_models(root: &std::path::Path) -> Result<(), String> {
        // Headless mode never loads the chat model (plan 2.1).
        msd_runtime::set_chat_enabled(!super::mode().headless);
        match super::models_dir_override() {
            Some(moved) => msd_runtime::start_models_in(
                root,
                &msd_types::paths::components_dir_in(root, Some(&moved)),
            ),
            None => msd_runtime::start_models(root),
        }
    }
    pub fn stop_models() {
        msd_runtime::shutdown();
    }
    pub fn allow_chat() {
        std::env::remove_var(super::HEADLESS_ENV);
        msd_runtime::set_chat_enabled(true);
    }
}

#[cfg(not(feature = "services"))]
mod services {
    pub fn start_pipe() -> Result<(), String> {
        Err("built without the services feature".to_string())
    }
    pub fn stop_pipe() {}
    pub fn start_models(_root: &std::path::Path) -> Result<(), String> {
        Err("built without the services feature".to_string())
    }
    pub fn stop_models() {}
    pub fn allow_chat() {}
}

fn idle_watch(app: AppHandle) {
    headless::touch();
    loop {
        std::thread::sleep(Duration::from_secs(30));
        let window_open = app.get_webview_window(MAIN_WINDOW).is_some();
        if headless::should_exit(
            mode().headless,
            window_open,
            headless::busy_count(),
            headless::idle_secs(),
        ) {
            tracing::info!("headless idle for 15 minutes; exiting");
            app.exit(0);
            return;
        }
    }
}

/// What to do with a window that hid itself because work was running when it was closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HiddenClose {
    /// Work still runs (or the window was opened again): leave things as they are.
    Keep,
    /// Headless copy: close the window and keep serving assistants.
    CloseWindow,
    /// Normal copy: the close the user asked for can finish now.
    Exit,
}

pub fn after_hidden_close(
    hidden_for_work: bool,
    work_running: bool,
    headless: bool,
) -> HiddenClose {
    if !hidden_for_work || work_running {
        HiddenClose::Keep
    } else if headless {
        HiddenClose::CloseWindow
    } else {
        HiddenClose::Exit
    }
}

fn hidden_close_watch(app: AppHandle) {
    loop {
        std::thread::sleep(Duration::from_secs(5));
        match after_hidden_close(
            HIDDEN_FOR_WORK.load(Ordering::SeqCst),
            headless::keeps_running_in_tray(),
            mode().headless,
        ) {
            HiddenClose::Keep => {}
            HiddenClose::CloseWindow => {
                HIDDEN_FOR_WORK.store(false, Ordering::SeqCst);
                tracing::info!("work finished; closing the hidden window");
                if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                    let _ = window.destroy();
                }
                tray::set_tooltip(&app, true, &current_settings().language);
            }
            HiddenClose::Exit => {
                tracing::info!("work finished; finishing the close");
                app.exit(0);
                return;
            }
        }
    }
}

fn create_main_window(app: &AppHandle) -> tauri::Result<()> {
    if app.get_webview_window(MAIN_WINDOW).is_some() {
        return Ok(());
    }
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == MAIN_WINDOW)
        .cloned()
        .unwrap_or_default();
    let theme = current_settings().theme;
    let dark = window_is_dark(&theme, msd_diag::system::apps_use_dark_theme());
    WebviewWindowBuilder::from_config(app, &config)?
        // No white frame before WebView2 paints the page (ULTRAPLAN 6.1).
        .background_color(window_background(dark))
        // The title bar and the page's `prefers-color-scheme` follow the stored choice.
        .theme(window_theme(&theme))
        .on_page_load(|window, payload| {
            if payload.event() == PageLoadEvent::Finished {
                let app = window.app_handle();
                emit_pending_navigation(app);
                if pending_screen_is_stale() {
                    take_pending_screen();
                } else {
                    emit_pending_screen(app, false);
                }
            }
        })
        .build()?;
    Ok(())
}

/// Dark window colours for `theme` (`system`, `light`, `dark`); System follows the Windows app
/// theme, light when it cannot be read.
pub fn window_is_dark(theme: &str, system_dark: Option<bool>) -> bool {
    match theme {
        "dark" => true,
        "light" => false,
        _ => system_dark.unwrap_or(false),
    }
}

pub fn window_background(dark: bool) -> tauri::window::Color {
    let (r, g, b) = if dark {
        DARK_BACKGROUND
    } else {
        LIGHT_BACKGROUND
    };
    tauri::window::Color(r, g, b, 255)
}

/// `None` follows Windows; an explicit choice also sets WebView2's preferred colour scheme.
pub fn window_theme(theme: &str) -> Option<tauri::Theme> {
    match theme {
        "dark" => Some(tauri::Theme::Dark),
        "light" => Some(tauri::Theme::Light),
        _ => None,
    }
}

/// After Settings changed the theme: the open window's title bar and background follow.
pub fn apply_window_theme(app: &AppHandle, theme: &str) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let dark = window_is_dark(theme, msd_diag::system::apps_use_dark_theme());
        let _ = window.set_theme(window_theme(theme));
        let _ = window.set_background_color(Some(window_background(dark)));
    }
}

/// Show (and create if needed) the main window, for the tray, a second launch or a deep link.
pub fn show_main_window(app: &AppHandle) {
    HIDDEN_FOR_WORK.store(false, Ordering::SeqCst);
    if app.get_webview_window(MAIN_WINDOW).is_none() {
        if let Err(err) = create_main_window(app) {
            tracing::error!("window could not open: {err}");
            return;
        }
        tray::set_tooltip(app, false, &current_settings().language);
        if mode().headless {
            // A person opened the copy the bridge started: answers may load now (plan 2.1).
            services::allow_chat();
        }
    }
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
    emit_pending_navigation(app);
}

pub fn quit(app: &AppHandle) {
    tracing::info!("quit from the tray");
    app.exit(0);
}

fn set_pending_navigation(nav: Navigation) {
    if let Ok(mut slot) = PENDING_NAV.lock() {
        *slot = Some(nav);
    }
}

fn emit_pending_navigation(app: &AppHandle) {
    let nav = PENDING_NAV.lock().ok().and_then(|mut slot| slot.take());
    if let Some(nav) = nav {
        if app
            .emit_to(MAIN_WINDOW, NAVIGATE_EVENT, nav.clone())
            .is_err()
        {
            set_pending_navigation(nav);
        }
    }
}

fn set_pending_screen(screen: &str) {
    if let Ok(mut slot) = PENDING_SCREEN.lock() {
        *slot = Some(screen.to_string());
    }
}

/// The screen the app was last opened for, once (the `app_take_screen` command).
pub fn take_pending_screen() -> Option<String> {
    PENDING_SCREEN.lock().ok().and_then(|mut slot| slot.take())
}

/// Connect was asked for, but every assistant has been answered since.
fn pending_screen_is_stale() -> bool {
    let connect = PENDING_SCREEN
        .lock()
        .ok()
        .is_some_and(|slot| slot.as_deref() == Some(CONNECT_SCREEN));
    connect && crate::mcp_host::policy().pending().is_empty()
}

fn emit_pending_screen(app: &AppHandle, take: bool) {
    let screen = PENDING_SCREEN.lock().ok().and_then(
        |mut slot| {
            if take {
                slot.take()
            } else {
                slot.clone()
            }
        },
    );
    if let Some(screen) = screen {
        let _ = app.emit_to(MAIN_WINDOW, SCREEN_EVENT, screen);
    }
}

/// Show the main window on `screen`, creating it if needed. A page that starts reads the screen
/// with `app_take_screen`; a page that is already running gets `app://screen`.
pub fn open_on_screen(app: &AppHandle, screen: &str) {
    let was_open = app.get_webview_window(MAIN_WINDOW).is_some();
    set_pending_screen(screen);
    show_main_window(app);
    if was_open {
        emit_pending_screen(app, true);
    }
}

/// Whether the person can see the main window right now.
fn window_visible(app: &AppHandle) -> bool {
    app.get_webview_window(MAIN_WINDOW).is_some_and(|window| {
        window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false)
    })
}

/// When to show an approval notification: not while the window is in view (the page asks),
/// and once per assistant every ten minutes (assistants repeat a refused call).
pub fn approval_notice_due(window_visible: bool, last_shown: Option<u64>, now: u64) -> bool {
    !window_visible
        && last_shown.is_none_or(|last| now < last || now - last >= APPROVAL_NOTICE_EVERY_SECS)
}

/// An assistant asked to search and nobody answered for it yet (lane L4's pending hook). With
/// no window in view (tray, headless) a notification asks; a click opens Connect.
pub fn approval_requested(app: &AppHandle, client: &str) {
    if window_visible(app) {
        return;
    }
    set_pending_screen(CONNECT_SCREEN);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let name = tray::display_client_name(client);
    let due = APPROVAL_NOTICES.lock().is_ok_and(|mut shown| {
        let last = shown.iter().find(|(n, _)| *n == name).map(|(_, at)| *at);
        let due = approval_notice_due(false, last, now);
        if due {
            shown.retain(|(n, _)| *n != name);
            shown.push((name.clone(), now));
        }
        due
    });
    if due {
        let language = current_settings().language;
        notify_with_id(
            app,
            APPROVAL_NOTIFICATION_ID,
            &tray::approval_notice(&language, &name),
        );
        tracing::info!("approval notification shown");
    }
}

/// A click on one of our notifications: the approval one opens Connect, any other the window.
fn register_notification_clicks(app: &AppHandle) {
    use tauri_plugin_notification::NotificationExt;
    let handle = app.clone();
    let _ = app.notification().on_action(move |performed| {
        if performed.action_id() != "tap" {
            return;
        }
        let id = performed.notification().map(|n| n.id());
        if id == Some(APPROVAL_NOTIFICATION_ID) {
            open_on_screen(&handle, CONNECT_SCREEN);
        } else {
            show_main_window(&handle);
        }
    });
}

/// Single-instance callback: a second launch focuses this one (or forwards a deep link).
pub fn on_second_instance(app: &AppHandle, args: Vec<String>, _cwd: String) {
    let launch = Launch::from_args(&args);
    headless::touch();
    if launch.quit_running {
        tracing::info!("asked to quit by the installer");
        app.exit(0);
        return;
    }
    if let Some(nav) = launch.navigation {
        tracing::info!("deep link accepted from a second launch");
        set_pending_navigation(nav);
        show_main_window(app);
        return;
    }
    tracing::info!(headless = launch.headless, "second launch");
    if launch.headless {
        // The bridge started another headless copy while this one runs: nothing to show.
        return;
    }
    show_main_window(app);
}

/// Close to the tray while downloads or answers run.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if window.label() != MAIN_WINDOW {
        return;
    }
    if let WindowEvent::CloseRequested { api, .. } = event {
        if headless::keeps_running_in_tray() {
            api.prevent_close();
            let _ = window.hide();
            HIDDEN_FOR_WORK.store(true, Ordering::SeqCst);
            if !CLOSE_NOTICE_SHOWN.swap(true, Ordering::SeqCst) {
                notify_background(window.app_handle());
            }
        }
    }
}

fn notify_background(app: &AppHandle) {
    let language = current_settings().language;
    notify(app, tray::downloads_continue_notice(&language));
}

/// A Windows notification from the app (local only).
fn notify(app: &AppHandle, body: &str) {
    notify_with_id(app, 0, body);
}

fn notify_with_id(app: &AppHandle, id: i32, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    let _ = app
        .notification()
        .builder()
        .id(id)
        .title("MuteScroll Desktop")
        .body(body)
        .show();
}

/// Tauri run loop events: stay alive in headless mode, clean up on exit.
pub fn on_run_event(_app: &AppHandle, event: RunEvent) {
    match event {
        RunEvent::ExitRequested {
            code: None, api, ..
        } => {
            // The last window closed. A headless process keeps serving assistants; work in
            // progress keeps running in the tray.
            if mode().headless || headless::keeps_running_in_tray() {
                api.prevent_exit();
            }
        }
        RunEvent::Exit => {
            tracing::info!("exiting");
            services::stop_pipe();
            services::stop_models();
            if !STARTED.load(Ordering::SeqCst) {
                msd_diag::mark_clean_exit(&state_dir());
            }
            if let Ok(mut slot) = LOG_GUARD.lock() {
                slot.take();
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_links_only_navigate() {
        assert_eq!(
            parse_deep_link("mutescroll-desktop://open?transcript=abc_12-3&t=754"),
            Some(Navigation {
                transcript: "abc_12-3".into(),
                t: 754
            })
        );
        assert_eq!(
            parse_deep_link("mutescroll-desktop://open/?transcript=abc"),
            Some(Navigation {
                transcript: "abc".into(),
                t: 0
            })
        );
        for bad in [
            "mutescroll-desktop://import?transcript=abc",
            "mutescroll-desktop://open?transcript=../x",
            "mutescroll-desktop://open?transcript=abc&t=-1",
            "mutescroll-desktop://open?transcript=abc&t=1.5",
            "mutescroll-desktop://open?transcript=abc&delete=1",
            "mutescroll-desktop://open?t=5",
            "mutescroll-desktop://open/evil?transcript=abc",
            "https://open?transcript=abc",
            "not a link",
        ] {
            assert_eq!(parse_deep_link(bad), None, "{bad}");
        }
    }

    #[test]
    fn launch_flags() {
        let args: Vec<String> = [
            "MuteScrollDesktop.exe",
            "--headless",
            "--safe-mode",
            "mutescroll-desktop://open?transcript=t1&t=5",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let launch = Launch::from_args(&args);
        assert!(launch.headless && launch.safe_mode_flag && !launch.quit_running);
        assert_eq!(launch.navigation.unwrap().t, 5);
        let plain = Launch::from_args(&["MuteScrollDesktop.exe".to_string()]);
        assert_eq!(plain, Launch::default());
        // The runtime reads the same switches.
        assert_eq!(HEADLESS_ENV, msd_runtime::models::HEADLESS_ENV);
        assert_eq!(safemode::SAFE_MODE_ENV, msd_runtime::models::SAFE_MODE_ENV);
    }

    #[test]
    fn a_window_hidden_for_work_finishes_closing_afterwards() {
        assert_eq!(after_hidden_close(false, false, false), HiddenClose::Keep);
        assert_eq!(after_hidden_close(true, true, false), HiddenClose::Keep);
        assert_eq!(after_hidden_close(true, false, false), HiddenClose::Exit);
        assert_eq!(
            after_hidden_close(true, false, true),
            HiddenClose::CloseWindow
        );
    }

    #[test]
    fn window_background_follows_the_stored_theme() {
        assert!(window_is_dark("dark", Some(false)));
        assert!(!window_is_dark("light", Some(true)));
        assert!(window_is_dark("system", Some(true)));
        assert!(!window_is_dark("system", Some(false)));
        assert!(!window_is_dark("system", None));
        assert_eq!(
            window_background(false),
            tauri::window::Color(0xf6, 0xf2, 0xea, 255)
        );
        assert_eq!(
            window_background(true),
            tauri::window::Color(0x14, 0x13, 0x0f, 255)
        );
        assert_eq!(window_theme("dark"), Some(tauri::Theme::Dark));
        assert_eq!(window_theme("light"), Some(tauri::Theme::Light));
        assert_eq!(window_theme("system"), None);
        // The same two colours the page paints first (ui mutescroll.app.css, ULTRAPLAN 6.1).
        let css = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../ui/src/themes/mutescroll/mutescroll.app.css"),
        )
        .unwrap();
        assert!(css.contains("background-color: #f6f2ea;"));
        assert!(css.contains("background-color: #14130f;"));
    }

    #[test]
    fn approval_notifications_only_when_no_window_is_in_view() {
        let now = 1_000_000;
        assert!(approval_notice_due(false, None, now));
        assert!(!approval_notice_due(true, None, now));
        // The same assistant repeating its call within ten minutes is not asked about again.
        assert!(!approval_notice_due(false, Some(now - 60), now));
        assert!(approval_notice_due(false, Some(now - 600), now));
        assert!(approval_notice_due(false, Some(now + 5), now));
        assert_eq!(
            take_pending_screen(),
            None,
            "nothing asked for a screen yet"
        );
        set_pending_screen(CONNECT_SCREEN);
        assert_eq!(take_pending_screen().as_deref(), Some(CONNECT_SCREEN));
        assert_eq!(take_pending_screen(), None);
    }

    /// The webview lockdown (plan 2.4): tight CSP, the main window created by `setup.rs`, the
    /// deep-link scheme, and capabilities without shell, fs, dialog, opener or deep-link APIs.
    #[test]
    fn webview_lockdown_is_tight() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let csp = conf["app"]["security"]["csp"].as_str().unwrap();
        let directives: std::collections::HashMap<&str, Vec<&str>> = csp
            .split(';')
            .filter_map(|part| {
                let mut words = part.split_whitespace();
                Some((words.next()?, words.collect()))
            })
            .collect();
        assert_eq!(directives["default-src"], vec!["'self'"]);
        assert_eq!(directives["script-src"], vec!["'self'"]);
        // Only the exact `<style>` texts Astryx 0.7.29 injects (apps/desktop/AGENTS.md):
        // CodeBlock's highlight rules and the chat list's scroll-anchoring rule.
        assert_eq!(
            directives["style-src"],
            vec![
                "'self'",
                "'sha256-Vl/kHOsgXXVOoitwAJzC/UrsYDjtwG+Tw8C3Z9det8U='",
                "'sha256-S3X78TfYa2X+eJlpah8LnW4Dq9tZQGGwE5PSRFXzGGo='",
            ]
        );
        // The slide rules need no hash only because the page ships them as a sheet and carries
        // the marker that makes Astryx skip its own `<style>`.
        let ui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui");
        let index = std::fs::read_to_string(ui.join("index.html")).unwrap();
        assert!(index.contains(r#"id="astryx-layer-slide-rules""#));
        assert!(ui
            .join("src/themes/mutescroll/astryx-layer-slide-rules.css")
            .is_file());
        assert_eq!(
            directives["connect-src"],
            vec!["ipc:", "http://ipc.localhost"]
        );
        for directive in ["object-src", "base-uri", "form-action", "frame-src"] {
            assert_eq!(directives[directive], vec!["'none'"], "{directive}");
        }
        assert!(!csp.contains("unsafe-eval") && !csp.contains("unsafe-inline"));
        assert!(!csp.contains("https:") && !csp.contains('*'));
        assert!(conf["app"]["security"]
            .get("dangerousDisableAssetCspModification")
            .is_none());
        let window = &conf["app"]["windows"][0];
        assert_eq!(window["label"], MAIN_WINDOW);
        assert_eq!(window["create"], false);
        assert_eq!(
            conf["plugins"]["deep-link"]["desktop"]["schemes"][0],
            DEEP_LINK_SCHEME
        );

        let caps: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        assert_eq!(caps["windows"], serde_json::json!([MAIN_WINDOW]));
        assert_eq!(caps["local"], true);
        assert!(caps.get("remote").is_none());
        let permissions: Vec<&str> = caps["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap())
            .collect();
        assert_eq!(
            permissions,
            vec![
                "core:event:allow-listen",
                "core:event:allow-unlisten",
                "core:app:allow-version"
            ]
        );
    }

    #[test]
    fn settings_round_trip_through_the_catalog() {
        let dir = std::env::temp_dir().join(format!(
            "msd-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = CatalogStore::open(dir.join("catalog.sqlite")).unwrap();
        assert_eq!(AppSettings::from_store(&store), AppSettings::default());
        let next = AppSettings {
            theme: "dark".into(),
            language: "el".into(),
            model: "larger".into(),
            advanced: true,
            proxy_mode: "manual".into(),
            proxy_url: Some("http://proxy.local:8080".into()),
            models_dir: Some(r"D:\models".into()),
            backup_schedule: "weekly".into(),
            backup_folder: Some(r"D:\backups".into()),
            backup_last_at: Some(42),
            download_limit_bps: Some(2_000_000),
            offline: true,
            onboarded: true,
            onboarding_step: 3,
        };
        next.write_to(&store).unwrap();
        drop(store);
        let reopened = CatalogStore::open(dir.join("catalog.sqlite")).unwrap();
        assert_eq!(AppSettings::from_store(&reopened), next);
        let cleared = AppSettings {
            proxy_url: None,
            download_limit_bps: None,
            offline: false,
            ..next
        };
        cleared.write_to(&reopened).unwrap();
        let read = AppSettings::from_store(&reopened);
        assert_eq!(read.proxy_url, None);
        assert_eq!(read.download_limit_bps, None);
        assert!(!read.offline);
        assert!(read.onboarded);
        // Settings saved by an older build (no new keys) read as the defaults.
        let old: AppSettings = serde_json::from_str(
            r#"{"theme":"dark","language":"en","model":"starter","advanced":false,
                "proxy_mode":"system","proxy_url":null,"models_dir":null,
                "backup_schedule":"off","backup_folder":null,"backup_last_at":null}"#,
        )
        .unwrap();
        assert_eq!(old.download_limit_bps, None);
        assert!(!old.offline && !old.onboarded);
        assert_eq!(old.onboarding_step, 0);
        drop(reopened);
        let _ = std::fs::remove_dir_all(dir);
    }
}
