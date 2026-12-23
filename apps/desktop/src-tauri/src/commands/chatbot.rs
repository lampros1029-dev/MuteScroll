//! Chat profile for Ask. Stays on this PC in catalog.sqlite.

use std::sync::{Mutex, OnceLock};

use msd_index::ChatbotRecord;
use serde::{Deserialize, Serialize};

use crate::setup::catalog;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chatbot {
    pub id: String,
    pub name: String,
    pub description: String,
    pub voice: String,
    pub instructions: String,
    pub language: String,
    pub length: String,
    pub strictness: String,
    pub starters: Vec<String>,
}

impl From<ChatbotRecord> for Chatbot {
    fn from(bot: ChatbotRecord) -> Self {
        Self {
            id: bot.id,
            name: bot.name,
            description: bot.description,
            voice: bot.voice,
            instructions: bot.instructions,
            language: bot.language,
            length: bot.length,
            strictness: bot.strictness,
            starters: bot.starters,
        }
    }
}

impl From<&Chatbot> for ChatbotRecord {
    fn from(bot: &Chatbot) -> Self {
        Self {
            id: bot.id.clone(),
            name: bot.name.clone(),
            description: bot.description.clone(),
            voice: bot.voice.clone(),
            instructions: bot.instructions.clone(),
            language: bot.language.clone(),
            length: bot.length.clone(),
            strictness: bot.strictness.clone(),
            starters: bot.starters.clone(),
        }
    }
}

fn memory() -> &'static Mutex<Chatbot> {
    static STORE: OnceLock<Mutex<Chatbot>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(Chatbot::from(ChatbotRecord::default_profile())))
}

fn load_bot() -> Result<Chatbot, String> {
    if let Some(store) = catalog() {
        let guard = store
            .lock()
            .map_err(|_| "Chat profile is busy. Try again.".to_string())?;
        return Ok(Chatbot::from(guard.load_chatbot()?));
    }
    let guard = memory()
        .lock()
        .map_err(|_| "Chat profile is busy. Try again.".to_string())?;
    Ok(guard.clone())
}

fn save_bot(bot: &Chatbot) -> Result<(), String> {
    if let Some(store) = catalog() {
        let guard = store
            .lock()
            .map_err(|_| "Chat profile is busy. Try again.".to_string())?;
        return guard.save_chatbot(&ChatbotRecord::from(bot));
    }
    let mut guard = memory()
        .lock()
        .map_err(|_| "Chat profile is busy. Try again.".to_string())?;
    *guard = bot.clone();
    Ok(())
}

#[tauri::command]
pub fn chatbot_list() -> Result<Vec<Chatbot>, String> {
    Ok(vec![load_bot()?])
}

#[tauri::command]
pub fn chatbot_save(
    id: Option<String>,
    name: Option<String>,
    description: Option<String>,
    voice: Option<String>,
    instructions: Option<String>,
    language: Option<String>,
    length: Option<String>,
    strictness: Option<String>,
    starters: Option<Vec<String>>,
) -> Result<Chatbot, String> {
    let mut bot = load_bot()?;
    if let Some(id) = id {
        bot.id = id;
    }
    if let Some(name) = name {
        bot.name = name;
    }
    if let Some(description) = description {
        bot.description = description;
    }
    if let Some(voice) = voice {
        bot.voice = voice;
    }
    if let Some(instructions) = instructions {
        bot.instructions = instructions.chars().take(600).collect();
    }
    if let Some(language) = language {
        bot.language = language;
    }
    if let Some(length) = length {
        bot.length = length;
    }
    if let Some(strictness) = strictness {
        bot.strictness = strictness;
    }
    if let Some(starters) = starters {
        bot.starters = starters.into_iter().take(4).collect();
    }
    save_bot(&bot)?;
    Ok(bot)
}

#[tauri::command]
pub fn chatbot_delete() -> Result<Chatbot, String> {
    let bot = Chatbot::from(ChatbotRecord::default_profile());
    if let Some(store) = catalog() {
        let guard = store
            .lock()
            .map_err(|_| "Chat profile is busy. Try again.".to_string())?;
        return Ok(Chatbot::from(guard.reset_chatbot()?));
    }
    save_bot(&bot)?;
    Ok(bot)
}
