//! Integrator-owned setup: in-memory engine until SQLite can link.
//! `main.rs` stays frozen, so commands reach this process-wide state directly.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use msd_engine::Engine;
use msd_index::CatalogStore;

static ENGINE: OnceLock<Mutex<Engine>> = OnceLock::new();
static SETTINGS: OnceLock<Mutex<AppSettings>> = OnceLock::new();
static CATALOG: OnceLock<Option<Mutex<CatalogStore>>> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct AppSettings {
    pub theme: String,
    pub model: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: "system".to_string(),
            model: "starter".to_string(),
        }
    }
}

pub fn engine() -> &'static Mutex<Engine> {
    ENGINE.get_or_init(|| {
        let engine = data_root()
            .and_then(|root| Engine::open(root).ok())
            .unwrap_or_else(Engine::new);
        Mutex::new(engine)
    })
}

fn data_root() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("MuteScrollDesktop"))
}

pub fn settings() -> &'static Mutex<AppSettings> {
    SETTINGS.get_or_init(|| Mutex::new(load_settings()))
}

pub fn catalog() -> Option<&'static Mutex<CatalogStore>> {
    CATALOG
        .get_or_init(|| {
            catalog_path()
                .and_then(|path| CatalogStore::open(path).ok())
                .map(Mutex::new)
        })
        .as_ref()
}

fn catalog_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(
        PathBuf::from(base)
            .join("MuteScrollDesktop")
            .join("catalog.sqlite"),
    )
}

fn load_settings() -> AppSettings {
    let mut next = AppSettings::default();
    if let Some(store) = catalog() {
        if let Ok(guard) = store.lock() {
            if let Ok(Some(theme)) = guard.setting("theme") {
                next.theme = theme;
            }
            if let Ok(Some(model)) = guard.setting("model") {
                next.model = model;
            }
        }
    }
    next
}

pub fn persist_settings(theme: &str, model: &str) {
    if let Some(store) = catalog() {
        if let Ok(guard) = store.lock() {
            let _ = guard.set_setting("theme", theme);
            let _ = guard.set_setting("model", model);
        }
    }
}
