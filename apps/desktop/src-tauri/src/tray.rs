//! Tray keeps downloads running when the window closes. Live tray I/O waits
//! for the Tauri build.

pub fn tray_tooltip() -> &'static str {
    "MuteScroll Desktop"
}

pub fn downloads_continue_notice() -> &'static str {
    "Downloads continue in the background"
}
