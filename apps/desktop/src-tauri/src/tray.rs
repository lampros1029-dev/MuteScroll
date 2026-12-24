//! Tray icon with Open and Quit. The window closes to the tray while downloads or answers run;
//! in headless mode the tray says the app is serving assistants.

use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::AppHandle;

pub const TRAY_ID: &str = "main";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayLabels {
    pub open: &'static str,
    pub quit: &'static str,
}

pub fn labels(language: &str) -> TrayLabels {
    if language == "el" {
        TrayLabels {
            open: "Άνοιγμα του MuteScroll Desktop",
            quit: "Έξοδος",
        }
    } else {
        TrayLabels {
            open: "Open MuteScroll Desktop",
            quit: "Quit",
        }
    }
}

pub fn tray_tooltip(headless: bool, language: &str) -> &'static str {
    match (headless, language == "el") {
        (true, false) => "MuteScroll Desktop · Serving your assistants",
        (true, true) => "MuteScroll Desktop · Εξυπηρετεί τους βοηθούς σου",
        (false, _) => "MuteScroll Desktop",
    }
}

pub fn downloads_continue_notice(language: &str) -> &'static str {
    if language == "el" {
        "Οι λήψεις και οι απαντήσεις συνεχίζονται στο παρασκήνιο. Άνοιξέ το ξανά από την περιοχή ειδοποιήσεων."
    } else {
        "Downloads and answers continue in the background. Open it again from the notification area."
    }
}

/// Create the tray icon. Safe to call once per process.
pub fn create(app: &AppHandle, headless: bool, language: &str) -> tauri::Result<()> {
    let text = labels(language);
    let open = MenuItemBuilder::with_id("open", text.open).build(app)?;
    let quit = MenuItemBuilder::with_id("quit", text.quit).build(app)?;
    let menu = MenuBuilder::new(app).items(&[&open, &quit]).build()?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(tray_tooltip(headless, language))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => crate::setup::show_main_window(app),
            "quit" => crate::setup::quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                crate::setup::show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    Ok(())
}

/// Update the tooltip, for example when a headless process opens its window.
pub fn set_tooltip(app: &AppHandle, headless: bool, language: &str) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(tray_tooltip(headless, language)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_in_english_and_greek() {
        assert_eq!(labels("en").open, "Open MuteScroll Desktop");
        assert_eq!(labels("el").quit, "Έξοδος");
        assert!(tray_tooltip(true, "en").contains("Serving your assistants"));
        assert_eq!(tray_tooltip(false, "el"), "MuteScroll Desktop");
        assert!(downloads_continue_notice("en").contains("background"));
    }
}
