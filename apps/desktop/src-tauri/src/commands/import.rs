//! File and paste import. Browser mock still sends names; Tauri later sends paths.

use msd_types::api::Transcript;

use crate::setup::engine;

#[tauri::command]
pub fn import_files(names: Option<Vec<String>>) -> Result<Vec<Transcript>, String> {
    let names = names.unwrap_or_default();
    let mut guard = engine()
        .lock()
        .map_err(|_| "Import is busy. Try again.".to_string())?;
    let mut added = Vec::new();
    for name in names {
        let body = format!("[00:00] Imported {name}.");
        guard.import_bytes(&name, body.as_bytes())?;
        added.push(Transcript {
            id: name.clone(),
            title: name,
            language: None,
        });
    }
    Ok(added)
}

#[tauri::command]
pub fn import_paste(text: Option<String>) -> Result<Vec<Transcript>, String> {
    let text = text.unwrap_or_default();
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut guard = engine()
        .lock()
        .map_err(|_| "Import is busy. Try again.".to_string())?;
    guard.import_bytes("paste.txt", text.as_bytes())?;
    Ok(vec![Transcript {
        id: "paste".to_string(),
        title: "Pasted transcript".to_string(),
        language: None,
    }])
}

const SAMPLE_EN: &str = include_str!("../../../resources/samples/en/sample-interview.txt");
const SAMPLE_EL: &str = include_str!("../../../resources/samples/el/sample-talk.txt");

#[tauri::command]
pub fn import_scan_downloads() -> Result<Vec<Transcript>, String> {
    let mut guard = engine()
        .lock()
        .map_err(|_| "Import is busy. Try again.".to_string())?;
    guard.import_bytes("sample-interview.txt", SAMPLE_EN.as_bytes())?;
    guard.import_bytes("sample-talk.txt", SAMPLE_EL.as_bytes())?;
    Ok(vec![
        Transcript {
            id: "sample-en".to_string(),
            title: "Sample interview".to_string(),
            language: Some("en".to_string()),
        },
        Transcript {
            id: "sample-el".to_string(),
            title: "Sample talk".to_string(),
            language: Some("el".to_string()),
        },
    ])
}
