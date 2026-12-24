//! Local settings: theme, language, model choice, Advanced toggle, proxy, models folder,
//! download limit, offline mode and the first-run walkthrough. Everything stays in
//! `catalog.sqlite` on this PC.

use serde::{Deserialize, Serialize};

use crate::setup::{persist_settings, settings, AppSettings};

/// Smallest download limit accepted (64 KB/s); `0` clears the limit.
pub const MIN_DOWNLOAD_LIMIT_BPS: u64 = 64 * 1024;

/// What the UI reads. `theme` and `model` keep their Phase 1 meaning; new fields are additive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub theme: String,
    pub model: String,
    pub language: String,
    pub advanced: bool,
    pub proxy_mode: String,
    pub proxy_url: Option<String>,
    pub models_dir: Option<String>,
    pub backup_schedule: String,
    pub backup_folder: Option<String>,
    pub backup_last_at: Option<u64>,
    /// This run is in safe mode (no GPU, no chat autoload, no background embedding).
    #[serde(default)]
    pub safe_mode: bool,
    /// The safe-mode banner in the app's language, while `safe_mode` is on.
    #[serde(default)]
    pub safe_mode_banner: Option<String>,
    /// Download speed cap in bytes per second; `null` means no cap.
    #[serde(default)]
    pub download_limit_bps: Option<u64>,
    /// Offline mode: downloads do not start and running ones pause.
    #[serde(default)]
    pub offline: bool,
    /// The first-run walkthrough was finished or skipped.
    #[serde(default)]
    pub onboarded: bool,
    /// The walkthrough step to come back to.
    #[serde(default)]
    pub onboarding_step: u8,
}

impl From<&AppSettings> for Settings {
    fn from(s: &AppSettings) -> Self {
        Self {
            theme: s.theme.clone(),
            model: s.model.clone(),
            language: s.language.clone(),
            advanced: s.advanced,
            proxy_mode: s.proxy_mode.clone(),
            proxy_url: s.proxy_url.clone(),
            models_dir: s.models_dir.clone(),
            backup_schedule: s.backup_schedule.clone(),
            backup_folder: s.backup_folder.clone(),
            backup_last_at: s.backup_last_at,
            safe_mode: false,
            safe_mode_banner: None,
            download_limit_bps: s.download_limit_bps,
            offline: s.offline,
            onboarded: s.onboarded,
            onboarding_step: s.onboarding_step,
        }
    }
}

impl Settings {
    /// Add this run's safe-mode state.
    pub fn with_mode(mut self, safe_mode: bool) -> Self {
        self.safe_mode = safe_mode;
        self.safe_mode_banner =
            safe_mode.then(|| crate::safemode::banner(&self.language).to_string());
        self
    }
}

/// Optional changes; `None` keeps the current value. Empty `proxy_url` / `models_dir` clear
/// them, and `download_limit_bps: 0` clears the limit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsPatch {
    pub theme: Option<String>,
    pub model: Option<String>,
    pub language: Option<String>,
    pub advanced: Option<bool>,
    pub proxy_mode: Option<String>,
    pub proxy_url: Option<String>,
    pub models_dir: Option<String>,
    pub download_limit_bps: Option<u64>,
    pub offline: Option<bool>,
    pub onboarded: Option<bool>,
    pub onboarding_step: Option<u8>,
}

/// English or Greek, by the language the settings will have.
fn say(el: bool, en: &str, el_text: &str) -> String {
    if el { el_text } else { en }.to_string()
}

/// Apply a patch with validation. Pure, so it is tested without a window. Errors are in the
/// language the settings will have.
pub fn apply_patch(current: &AppSettings, patch: SettingsPatch) -> Result<AppSettings, String> {
    let mut next = current.clone();
    let el = patch.language.as_deref().unwrap_or(&current.language) == "el";
    if let Some(language) = patch.language {
        if !matches!(language.as_str(), "en" | "el") {
            return Err(
                "Language must be English or Greek. / Η γλώσσα πρέπει να είναι Αγγλικά ή Ελληνικά."
                    .to_string(),
            );
        }
        next.language = language;
    }
    if let Some(theme) = patch.theme {
        if !matches!(theme.as_str(), "system" | "light" | "dark") {
            return Err(say(
                el,
                "Theme must be System, Light or Dark.",
                "Το θέμα πρέπει να είναι Σύστημα, Ανοιχτό ή Σκούρο.",
            ));
        }
        next.theme = theme;
    }
    if let Some(model) = patch.model {
        if !valid_model_choice(&model) {
            return Err(say(
                el,
                "That model choice is not available.",
                "Αυτή η επιλογή μοντέλου δεν είναι διαθέσιμη.",
            ));
        }
        next.model = model;
    }
    if let Some(advanced) = patch.advanced {
        next.advanced = advanced;
    }
    if let Some(mode) = patch.proxy_mode {
        if !matches!(mode.as_str(), "system" | "none" | "manual") {
            return Err(say(
                el,
                "Proxy must be System, None or Manual.",
                "Ο διακομιστής μεσολάβησης πρέπει να είναι Σύστημα, Κανένας ή Χειροκίνητος.",
            ));
        }
        next.proxy_mode = mode;
    }
    if let Some(url) = patch.proxy_url {
        let url = url.trim().to_string();
        next.proxy_url = if url.is_empty() {
            None
        } else {
            Some(validate_proxy_url(&url, el)?)
        };
    }
    if next.proxy_mode == "manual" && next.proxy_url.is_none() {
        return Err(proxy_example(el));
    }
    if let Some(dir) = patch.models_dir {
        let dir = dir.trim().to_string();
        next.models_dir = if dir.is_empty() {
            None
        } else {
            Some(validate_models_dir(&dir, el)?)
        };
    }
    if let Some(limit) = patch.download_limit_bps {
        next.download_limit_bps = match limit {
            0 => None,
            bps if bps < MIN_DOWNLOAD_LIMIT_BPS => {
                return Err(say(
                    el,
                    "The download limit must be at least 64 KB/s.",
                    "Το όριο λήψης πρέπει να είναι τουλάχιστον 64 KB/s.",
                ))
            }
            bps => Some(bps),
        };
    }
    if let Some(offline) = patch.offline {
        next.offline = offline;
    }
    if let Some(onboarded) = patch.onboarded {
        next.onboarded = onboarded;
    }
    if let Some(step) = patch.onboarding_step {
        next.onboarding_step = step;
    }
    Ok(next)
}

/// `starter`, `larger`, or a model id (letters, digits, `.`, `_`, `-`; up to 80 characters).
pub fn valid_model_choice(model: &str) -> bool {
    matches!(model, "starter" | "larger")
        || (!model.is_empty()
            && model.len() <= 80
            && model
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
}

fn proxy_example(el: bool) -> String {
    say(
        el,
        "Enter a proxy address, for example http://proxy.example:8080.",
        "Γράψε τη διεύθυνση του διακομιστή μεσολάβησης, για παράδειγμα http://proxy.example:8080.",
    )
}

/// `http://host:port`, `https://host:port` or `socks5://host:port`, with no user name or password
/// (credentials never go into settings).
pub fn validate_proxy_url(raw: &str, el: bool) -> Result<String, String> {
    let url = tauri::Url::parse(raw).map_err(|_| proxy_example(el))?;
    if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h") {
        return Err(say(
            el,
            "The proxy address must start with http://, https:// or socks5://.",
            "Η διεύθυνση του διακομιστή μεσολάβησης πρέπει να αρχίζει με http://, https:// ή socks5://.",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(say(
            el,
            "Leave the user name and password out of the proxy address.",
            "Μη βάζεις όνομα χρήστη και κωδικό στη διεύθυνση του διακομιστή μεσολάβησης.",
        ));
    }
    let host = url.host_str().filter(|h| !h.is_empty()).ok_or_else(|| {
        say(
            el,
            "The proxy address needs a host name.",
            "Η διεύθυνση του διακομιστή μεσολάβησης χρειάζεται όνομα διακομιστή.",
        )
    })?;
    let port = url.port_or_known_default().ok_or_else(|| {
        say(
            el,
            "The proxy address needs a port.",
            "Η διεύθυνση του διακομιστή μεσολάβησης χρειάζεται θύρα.",
        )
    })?;
    if !(url.path().is_empty() || url.path() == "/") || url.query().is_some() {
        return Err(say(
            el,
            "The proxy address is only a host and a port.",
            "Η διεύθυνση του διακομιστή μεσολάβησης έχει μόνο διακομιστή και θύρα.",
        ));
    }
    Ok(format!("{}://{host}:{port}", url.scheme()))
}

/// An absolute local folder that is not OneDrive or a network drive.
pub fn validate_models_dir(raw: &str, el: bool) -> Result<String, String> {
    let path = std::path::Path::new(raw);
    if let Some(problem) = msd_diag::location_problem(path) {
        return Err(if el {
            problem.message_el()
        } else {
            problem.message()
        }
        .to_string());
    }
    Ok(raw.to_string())
}

#[tauri::command]
pub fn settings_get() -> Result<Settings, String> {
    let guard = settings()
        .lock()
        .map_err(|_| "Settings are busy. Try again.".to_string())?;
    Ok(Settings::from(&*guard).with_mode(crate::setup::mode().safe_mode))
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "snake_case")]
pub fn settings_set(
    theme: Option<String>,
    model: Option<String>,
    language: Option<String>,
    advanced: Option<bool>,
    proxy_mode: Option<String>,
    proxy_url: Option<String>,
    models_dir: Option<String>,
    download_limit_bps: Option<u64>,
    offline: Option<bool>,
    onboarded: Option<bool>,
    onboarding_step: Option<u8>,
) -> Result<Settings, String> {
    let mut guard = settings()
        .lock()
        .map_err(|_| "Settings are busy. Try again.".to_string())?;
    let next = apply_patch(
        &guard,
        SettingsPatch {
            theme,
            model,
            language,
            advanced,
            proxy_mode,
            proxy_url,
            models_dir,
            download_limit_bps,
            offline,
            onboarded,
            onboarding_step,
        },
    )?;
    if let Err(err) = persist_settings(&next) {
        tracing::warn!("settings kept for this session only: {err}");
    }
    let language_changed = next.language != guard.language;
    let theme_changed = next.theme != guard.theme;
    let net_changed = next.proxy_mode != guard.proxy_mode
        || next.proxy_url != guard.proxy_url
        || next.download_limit_bps != guard.download_limit_bps
        || next.offline != guard.offline;
    let went_offline = next.offline && !guard.offline;
    let went_online = !next.offline && guard.offline;
    *guard = next;
    let result = Settings::from(&*guard).with_mode(crate::setup::mode().safe_mode);
    drop(guard);
    if net_changed {
        // Downloads that start or resume from now on use the new proxy, limit and offline mode.
        crate::commands::components::refresh_net_with(went_offline, went_online);
    }
    if let Some(app) = crate::setup::app_handle() {
        if language_changed {
            crate::tray::set_tooltip(app, crate::setup::mode().headless, &result.language);
        }
        if theme_changed {
            crate::setup::apply_window_theme(app, &result.theme);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_every_field() {
        let base = AppSettings::default();
        let next = apply_patch(
            &base,
            SettingsPatch {
                theme: Some("dark".into()),
                language: Some("el".into()),
                model: Some("qwen3.5-4b-q4_k_m".into()),
                advanced: Some(true),
                proxy_mode: Some("manual".into()),
                proxy_url: Some(" http://proxy.local:3128/ ".into()),
                models_dir: Some(r"D:\msd-tmp\shell\models".into()),
                download_limit_bps: Some(2_000_000),
                offline: Some(true),
                onboarded: Some(true),
                onboarding_step: Some(2),
            },
        )
        .unwrap();
        assert_eq!(next.theme, "dark");
        assert_eq!(next.language, "el");
        assert!(next.advanced);
        assert_eq!(next.proxy_url.as_deref(), Some("http://proxy.local:3128"));
        assert_eq!(next.models_dir.as_deref(), Some(r"D:\msd-tmp\shell\models"));
        assert_eq!(next.download_limit_bps, Some(2_000_000));
        assert!(next.offline && next.onboarded);
        assert_eq!(next.onboarding_step, 2);

        let bad = |patch: SettingsPatch| apply_patch(&base, patch).unwrap_err();
        assert!(bad(SettingsPatch {
            theme: Some("neon".into()),
            ..Default::default()
        })
        .contains("Theme"));
        assert!(bad(SettingsPatch {
            language: Some("fr".into()),
            ..Default::default()
        })
        .contains("Language"));
        assert!(bad(SettingsPatch {
            model: Some("../../evil".into()),
            ..Default::default()
        })
        .contains("model"));
        assert!(bad(SettingsPatch {
            proxy_mode: Some("manual".into()),
            ..Default::default()
        })
        .contains("proxy address"));
        assert!(bad(SettingsPatch {
            proxy_url: Some("http://user:pw@proxy:8080".into()),
            ..Default::default()
        })
        .contains("password"));
        assert!(bad(SettingsPatch {
            proxy_url: Some("ftp://proxy:21".into()),
            ..Default::default()
        })
        .contains("http://"));
        assert!(bad(SettingsPatch {
            models_dir: Some(r"\\nas\models".into()),
            ..Default::default()
        })
        .contains("network"));
        assert!(bad(SettingsPatch {
            models_dir: Some("models".into()),
            ..Default::default()
        })
        .contains("this PC"));
        assert!(bad(SettingsPatch {
            download_limit_bps: Some(1_000),
            ..Default::default()
        })
        .contains("64 KB/s"));
        // Errors follow the language the settings will have.
        assert!(bad(SettingsPatch {
            language: Some("el".into()),
            theme: Some("neon".into()),
            ..Default::default()
        })
        .contains("Σκούρο"));
        let greek = AppSettings {
            language: "el".into(),
            ..AppSettings::default()
        };
        assert!(apply_patch(
            &greek,
            SettingsPatch {
                download_limit_bps: Some(10),
                ..Default::default()
            }
        )
        .unwrap_err()
        .contains("όριο λήψης"));
        assert!(apply_patch(
            &greek,
            SettingsPatch {
                proxy_url: Some("http://user:pw@proxy:8080".into()),
                ..Default::default()
            }
        )
        .unwrap_err()
        .contains("κωδικό"));
        // Clearing values.
        let cleared = apply_patch(
            &next,
            SettingsPatch {
                proxy_mode: Some("system".into()),
                proxy_url: Some(String::new()),
                models_dir: Some(" ".into()),
                download_limit_bps: Some(0),
                offline: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cleared.proxy_url, None);
        assert_eq!(cleared.models_dir, None);
        assert_eq!(cleared.download_limit_bps, None);
        assert!(!cleared.offline);
        // Untouched fields keep their value.
        assert!(cleared.onboarded);
        assert_eq!(cleared.onboarding_step, 2);
    }

    #[test]
    fn ui_shape_keeps_theme_and_model() {
        let json = serde_json::to_value(Settings::from(&AppSettings::default())).unwrap();
        assert_eq!(json["theme"], "system");
        assert_eq!(json["model"], "starter");
        assert_eq!(json["language"], "en");
        assert_eq!(json["advanced"], false);
        assert_eq!(json["safe_mode"], false);
        assert!(json["safe_mode_banner"].is_null());
        // The exact field names the UI reads and sends to settings_set.
        assert!(json["download_limit_bps"].is_null());
        assert_eq!(json["offline"], false);
        assert_eq!(json["onboarded"], false);
        assert_eq!(json["onboarding_step"], 0);
        let safe = Settings::from(&AppSettings {
            language: "el".into(),
            ..AppSettings::default()
        })
        .with_mode(true);
        assert!(safe.safe_mode);
        assert!(safe.safe_mode_banner.unwrap().contains("ασφαλή"));
    }
}
