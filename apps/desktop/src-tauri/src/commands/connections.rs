//! Connections log stores client ids only. Query text stays off by default.

use msd_types::api::ClientState;

use crate::setup::catalog;

#[tauri::command]
pub fn connections_log() -> Result<Vec<ClientState>, String> {
    let Some(store) = catalog() else {
        return Ok(Vec::new());
    };
    let guard = store
        .lock()
        .map_err(|_| "Connections log is busy. Try again.".to_string())?;
    let rows = guard.list_connections()?;
    Ok(rows
        .into_iter()
        .map(|(id, connected)| ClientState { id, connected })
        .collect())
}
