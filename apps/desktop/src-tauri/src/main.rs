//! MuteScroll Desktop entry point. Command bodies live in `commands/<area>.rs`; lanes only
//! append their command paths to `generate_handler!`. Startup lives in `setup.rs` (lane L5).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge_update;
mod commands;
mod core_kinds;
mod core_text;
mod datamove;
mod headless;
mod manifest;
mod manifest_state;
mod mcp_host;
mod safemode;
mod setup;
mod startcheck;
mod testseam;
mod tray;
mod update;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let launch = setup::Launch::from_args(&args);
    setup::boot(&launch);
    let app = tauri::Builder::default()
        // Single instance first: a second launch hands its arguments over and exits.
        .plugin(tauri_plugin_single_instance::init(
            setup::on_second_instance,
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .setup(move |app| setup::on_setup(app, launch))
        .on_window_event(setup::on_window_event)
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
            commands::components::components_pause_all,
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
            commands::chat::chat_status,
            commands::copy::copy_answer,
            commands::copy::copy_cited_passages,
            commands::transcript::transcript_list,
            commands::library::library_add_transcripts,
            commands::import::import_sample,
            commands::import::import_choose,
            commands::system::runtime_status,
            commands::system::app_take_screen,
            commands::system::app_self_test,
            commands::update::update_status,
            commands::update::update_check,
            commands::update::update_install,
            commands::repair::repair_remove_models,
            commands::repair::repair_move_data,
            commands::repair::repair_move_result,
            commands::repair::repair_reinstall_previous,
            commands::system::app_notices,
            // Wave 3, groups RT and EN (registered by SH, the main.rs owner).
            commands::components::components_allow_metered,
            commands::components::components_network,
            commands::import::import_merge_duplicate,
            commands::import::import_keep_both,
        ])
        .build(tauri::generate_context!())
        .expect("error while starting MuteScroll Desktop");
    app.run(setup::on_run_event);
}
