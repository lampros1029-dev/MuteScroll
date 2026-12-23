//! Frozen after Phase 1. Command bodies live in `commands/<area>.rs`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge_update;
mod commands;
mod headless;
mod mcp_host;
mod safemode;
mod setup;
mod tray;
mod update;

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            commands::library::library_list,
            commands::library::library_create,
            commands::library::library_rename,
            commands::library::library_delete,
            commands::library::library_set_shared,
            commands::import::import_files,
            commands::import::import_paste,
            commands::import::import_scan_downloads,
            commands::backup::backup_create,
            commands::backup::backup_restore,
            commands::backup::backup_set_schedule,
            commands::assistants::assistants_set_allowed,
            commands::assistants::assistants_decide_client,
            commands::transcript::transcript_get,
            commands::transcript::transcript_update_meta,
            commands::transcript::transcript_read,
            commands::transcript::transcript_delete,
            commands::search::search_query,
            commands::chat::chat_ask,
            commands::chat::chat_stop,
            commands::chat::chat_list,
            commands::chat::chat_get,
            commands::chat::chat_delete,
            commands::chat::chat_export,
            commands::chatbot::chatbot_list,
            commands::chatbot::chatbot_save,
            commands::chatbot::chatbot_delete,
            commands::components::components_list,
            commands::components::components_start,
            commands::components::components_pause,
            commands::components::components_resume,
            commands::components::components_cancel,
            commands::components::components_verify,
            commands::components::components_remove,
            commands::components::components_move,
            commands::components::components_import_file,
            commands::system::system_probe,
            commands::settings::settings_get,
            commands::settings::settings_set,
            commands::connect::connect_detect,
            commands::connect::connect_preview,
            commands::connect::connect_apply,
            commands::connect::connect_remove,
            commands::connect::connect_selftest,
            commands::connections::connections_log,
            commands::pack::pack_export,
            commands::copy::copy_cited,
            commands::diag::diag_create,
            commands::repair::repair_verify,
            commands::repair::repair_rebuild_index,
            commands::repair::repair_restore_backup,
            commands::repair::repair_reset_settings,
            commands::repair::repair_safe_mode,
            commands::open_external::open_external,
        ])
        .run(tauri::generate_context!())
        .expect("error while running MuteScroll Desktop");
}
