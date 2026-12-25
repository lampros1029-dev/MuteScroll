//! Chatbot profiles (D25): name, description, voice preset, instructions (≤ 600 characters,
//! style only), answer language, length, strictness, up to 4 starter questions, libraries.
//! Profiles stay on this PC in catalog.sqlite. "Ask my transcripts" always exists; deleting it
//! resets it.
//!
//! The catalog's chatbot table has no library column or delete yet (lane L1 owns `msd-index`),
//! so library scope and deletions are kept in catalog settings (`chatbot.libraries.<id>`,
//! `chatbot.deleted.<id>`) until it does.

use std::sync::{Mutex, OnceLock};

use msd_index::{CatalogStore, ChatbotRecord};
use msd_llm::budget::Tier;
use msd_llm::lang::Lang;
use msd_llm::profile::{Profile, DEFAULT_ID};
use serde::{Deserialize, Serialize};

use crate::setup::catalog;

const LIBRARIES_KEY: &str = "chatbot.libraries.";
const DELETED_KEY: &str = "chatbot.deleted.";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// Library ids this chatbot answers from; empty means every library.
    #[serde(default)]
    pub libraries: Vec<String>,
    /// "Ask my transcripts": cannot be deleted (Delete resets it).
    #[serde(default)]
    pub is_default: bool,
    /// "Long instructions shorten answers on this PC." when they pass the tier's persona budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl From<&Profile> for Chatbot {
    fn from(profile: &Profile) -> Self {
        Self {
            id: profile.id.clone(),
            name: profile.name.clone(),
            description: profile.description.clone(),
            voice: profile.voice.clone(),
            instructions: profile.instructions.clone(),
            language: profile.language.clone(),
            length: profile.length.clone(),
            strictness: profile.strictness.clone(),
            starters: profile.starters.clone(),
            libraries: profile.library_ids.clone(),
            is_default: profile.id == DEFAULT_ID,
            warning: instructions_warning(profile),
        }
    }
}

/// Fields a save may carry; every one is optional.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ChatbotInput {
    pub id: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub voice: Option<String>,
    pub instructions: Option<String>,
    pub language: Option<String>,
    pub length: Option<String>,
    pub strictness: Option<String>,
    pub starters: Option<Vec<String>>,
    pub libraries: Option<Vec<String>>,
}

impl ChatbotInput {
    fn apply(self, mut profile: Profile) -> Profile {
        if let Some(name) = self.name {
            profile.name = name;
        }
        if let Some(description) = self.description {
            profile.description = description;
        }
        if let Some(voice) = self.voice {
            profile.voice = voice;
        }
        if let Some(instructions) = self.instructions {
            profile.instructions = instructions;
        }
        if let Some(language) = self.language {
            profile.language = language;
        }
        if let Some(length) = self.length {
            profile.length = length;
        }
        if let Some(strictness) = self.strictness {
            profile.strictness = strictness;
        }
        if let Some(starters) = self.starters {
            profile.starters = starters;
        }
        if let Some(libraries) = self.libraries {
            profile.library_ids = libraries;
        }
        profile
    }

    /// Later values win: explicit fields override the nested `profile` object.
    fn merged_over(self, base: ChatbotInput) -> ChatbotInput {
        ChatbotInput {
            id: self.id.or(base.id),
            name: self.name.or(base.name),
            description: self.description.or(base.description),
            voice: self.voice.or(base.voice),
            instructions: self.instructions.or(base.instructions),
            language: self.language.or(base.language),
            length: self.length.or(base.length),
            strictness: self.strictness.or(base.strictness),
            starters: self.starters.or(base.starters),
            libraries: self.libraries.or(base.libraries),
        }
    }
}

/// "Long instructions shorten answers on this PC." (§4.5) on the current model's tier.
pub fn instructions_warning(profile: &Profile) -> Option<String> {
    if profile.instructions.trim().is_empty() {
        return None;
    }
    let tier = msd_types::models()
        .chat()
        .map(|model| Tier::from_context(model.context_tokens()))
        .unwrap_or(Tier::T2);
    let persona = format!("{}\n{}", profile.voice_line(), profile.instructions);
    let tokens = msd_llm::fake::estimate_tokens(&persona);
    if tokens <= tier.budget().persona {
        return None;
    }
    Some(
        match msd_llm::lang::resolve(&profile.language, &profile.instructions) {
            Lang::El => {
                "Οι μεγάλες οδηγίες μικραίνουν τις απαντήσεις σε αυτόν τον υπολογιστή.".into()
            }
            Lang::En => "Long instructions shorten answers on this PC.".into(),
        },
    )
}

fn record_to_profile(record: &ChatbotRecord, library_ids: Vec<String>) -> Profile {
    Profile {
        id: record.id.clone(),
        name: record.name.clone(),
        description: record.description.clone(),
        voice: record.voice.clone(),
        instructions: record.instructions.clone(),
        language: record.language.clone(),
        length: record.length.clone(),
        strictness: record.strictness.clone(),
        starters: record.starters.clone(),
        library_ids,
    }
    .normalized()
}

// The struct update keeps this compiling when lane L1 adds catalog fields (for example the
// requested `library_ids` column); today every field is set, which clippy flags.
#[allow(clippy::needless_update)]
fn profile_to_record(profile: &Profile) -> ChatbotRecord {
    ChatbotRecord {
        id: profile.id.clone(),
        name: profile.name.clone(),
        description: profile.description.clone(),
        voice: profile.voice.clone(),
        instructions: profile.instructions.clone(),
        language: profile.language.clone(),
        length: profile.length.clone(),
        strictness: profile.strictness.clone(),
        starters: profile.starters.clone(),
        ..ChatbotRecord::default_profile()
    }
}

fn default_profile() -> Profile {
    record_to_profile(&ChatbotRecord::default_profile(), Vec::new())
}

fn libraries_of(store: &CatalogStore, id: &str) -> Vec<String> {
    store
        .setting(&format!("{LIBRARIES_KEY}{id}"))
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn is_deleted(store: &CatalogStore, id: &str) -> bool {
    store
        .setting(&format!("{DELETED_KEY}{id}"))
        .ok()
        .flatten()
        .is_some_and(|value| value == "1")
}

/// Every chatbot, "Ask my transcripts" first, then by most recent change.
pub fn list_profiles(store: &CatalogStore) -> Result<Vec<Profile>, String> {
    let mut out: Vec<Profile> = Vec::new();
    for record in store.list_chatbots()? {
        if record.id != DEFAULT_ID && is_deleted(store, &record.id) {
            continue;
        }
        let libraries = libraries_of(store, &record.id);
        out.push(record_to_profile(&record, libraries));
    }
    if !out.iter().any(|p| p.id == DEFAULT_ID) {
        let profile = default_profile();
        store.save_chatbot(&profile_to_record(&profile))?;
        out.push(profile);
    }
    out.sort_by_key(|p| p.id != DEFAULT_ID);
    Ok(out)
}

/// The chatbot with this id (or, for assistants, this name), else "Ask my transcripts".
pub fn find_profile(store: &CatalogStore, id: Option<&str>) -> Result<Profile, String> {
    let list = list_profiles(store)?;
    let wanted = id.map(str::trim).filter(|id| !id.is_empty());
    Ok(wanted
        .and_then(|id| {
            list.iter()
                .find(|p| p.id == id)
                .or_else(|| {
                    list.iter()
                        .find(|p| p.name.to_lowercase() == id.to_lowercase())
                })
                .cloned()
        })
        .or_else(|| list.iter().find(|p| p.id == DEFAULT_ID).cloned())
        .unwrap_or_else(default_profile))
}

fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("bot-{now}-{}", SEQ.fetch_add(1, Ordering::Relaxed))
}

/// Create or update a chatbot. An unknown id creates one; no id creates one with a new id.
pub fn save_profile(store: &CatalogStore, input: ChatbotInput) -> Result<Profile, String> {
    let list = list_profiles(store)?;
    let id = input
        .id
        .clone()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .unwrap_or_else(new_id);
    let base = list
        .iter()
        .find(|p| p.id == id)
        .cloned()
        .unwrap_or_else(|| Profile {
            id: id.clone(),
            ..default_profile()
        });
    let profile = input.apply(base).normalized();
    store.save_chatbot(&profile_to_record(&profile))?;
    store.set_setting(
        &format!("{LIBRARIES_KEY}{}", profile.id),
        &serde_json::to_string(&profile.library_ids).map_err(|err| err.to_string())?,
    )?;
    store.set_setting(&format!("{DELETED_KEY}{}", profile.id), "0")?;
    Ok(profile)
}

/// Delete a chatbot; "Ask my transcripts" is reset instead. Returns "Ask my transcripts".
pub fn delete_profile(store: &CatalogStore, id: Option<&str>) -> Result<Profile, String> {
    let id = id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(DEFAULT_ID);
    if id == DEFAULT_ID {
        let profile = default_profile();
        store.save_chatbot(&profile_to_record(&profile))?;
        store.set_setting(&format!("{LIBRARIES_KEY}{DEFAULT_ID}"), "[]")?;
        return Ok(profile);
    }
    store.set_setting(&format!("{DELETED_KEY}{id}"), "1")?;
    find_profile(store, Some(DEFAULT_ID))
}

fn memory() -> &'static Mutex<Vec<Profile>> {
    static STORE: OnceLock<Mutex<Vec<Profile>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(vec![default_profile()]))
}

fn busy() -> String {
    "Chat profile is busy. Try again.".to_string()
}

/// The profile an answer uses: from the catalog, else (no data folder) from memory.
pub fn profile_for(id: Option<&str>) -> Profile {
    if let Some(store) = catalog() {
        if let Ok(guard) = store.lock() {
            if let Ok(profile) = find_profile(&guard, id) {
                return profile;
            }
        }
    }
    let list = memory().lock().map(|g| g.clone()).unwrap_or_default();
    id.and_then(|id| list.iter().find(|p| p.id == id).cloned())
        .or_else(|| list.first().cloned())
        .unwrap_or_else(default_profile)
}

#[tauri::command(async)]
pub fn chatbot_list() -> Result<Vec<Chatbot>, String> {
    if let Some(store) = catalog() {
        let guard = store.lock().map_err(|_| busy())?;
        return Ok(list_profiles(&guard)?.iter().map(Chatbot::from).collect());
    }
    let guard = memory().lock().map_err(|_| busy())?;
    Ok(guard.iter().map(Chatbot::from).collect())
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(async, rename_all = "snake_case")]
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
    libraries: Option<Vec<String>>,
    profile: Option<ChatbotInput>,
) -> Result<Chatbot, String> {
    let input = ChatbotInput {
        id,
        name,
        description,
        voice,
        instructions,
        language,
        length,
        strictness,
        starters,
        libraries,
    }
    .merged_over(profile.unwrap_or_default());
    if let Some(store) = catalog() {
        let guard = store.lock().map_err(|_| busy())?;
        return Ok(Chatbot::from(&save_profile(&guard, input)?));
    }
    let mut guard = memory().lock().map_err(|_| busy())?;
    let id = input
        .id
        .clone()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(new_id);
    let base = guard
        .iter()
        .find(|p| p.id == id)
        .cloned()
        .unwrap_or_else(|| Profile {
            id: id.clone(),
            ..default_profile()
        });
    let saved = input.apply(base).normalized();
    guard.retain(|p| p.id != saved.id);
    guard.push(saved.clone());
    guard.sort_by_key(|p| p.id != DEFAULT_ID);
    Ok(Chatbot::from(&saved))
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn chatbot_delete(id: Option<String>) -> Result<Chatbot, String> {
    if let Some(store) = catalog() {
        let guard = store.lock().map_err(|_| busy())?;
        return Ok(Chatbot::from(&delete_profile(&guard, id.as_deref())?));
    }
    let mut guard = memory().lock().map_err(|_| busy())?;
    match id.as_deref().filter(|id| *id != DEFAULT_ID) {
        Some(id) => guard.retain(|p| p.id != id),
        None => {
            guard.retain(|p| p.id != DEFAULT_ID);
            guard.insert(0, default_profile());
        }
    }
    Ok(Chatbot::from(&default_profile()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> CatalogStore {
        CatalogStore::open_in_memory().unwrap()
    }

    #[test]
    fn default_chatbot_always_exists_and_comes_first() {
        let store = store();
        let first = save_profile(
            &store,
            ChatbotInput {
                id: Some("bot-a".into()),
                name: Some("Coach".into()),
                voice: Some("coach".into()),
                ..ChatbotInput::default()
            },
        )
        .unwrap();
        assert_eq!(first.voice, "coach");
        let list = list_profiles(&store).unwrap();
        assert_eq!(list[0].id, DEFAULT_ID);
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn saves_every_field_with_limits_and_libraries() {
        let store = store();
        let saved = save_profile(
            &store,
            ChatbotInput {
                id: Some("bot-b".into()),
                name: Some("Μαθήματα".into()),
                description: Some("Lessons".into()),
                voice: Some("teacher".into()),
                instructions: Some("x".repeat(900)),
                language: Some("el".into()),
                length: Some("short".into()),
                strictness: Some("strict".into()),
                starters: Some((1..=6).map(|i| format!("Q{i}?")).collect()),
                libraries: Some(vec!["lib_a".into(), "lib_b".into()]),
            },
        )
        .unwrap();
        assert_eq!(saved.instructions.chars().count(), 600);
        assert_eq!(saved.starters.len(), 4);
        let loaded = find_profile(&store, Some("bot-b")).unwrap();
        assert_eq!(loaded.name, "Μαθήματα");
        assert_eq!(loaded.language, "el");
        assert_eq!(loaded.strictness, "strict");
        assert_eq!(loaded.library_ids, vec!["lib_a", "lib_b"]);
        // Assistants may name a chatbot instead of passing its id.
        assert_eq!(find_profile(&store, Some("μαθήματα")).unwrap().id, "bot-b");
        // A partial save keeps the other fields.
        let renamed = save_profile(
            &store,
            ChatbotInput {
                id: Some("bot-b".into()),
                name: Some("Lessons".into()),
                ..ChatbotInput::default()
            },
        )
        .unwrap();
        assert_eq!(renamed.voice, "teacher");
        assert_eq!(renamed.library_ids, vec!["lib_a", "lib_b"]);
        assert!(Chatbot::from(&renamed).warning.is_some());
    }

    #[test]
    fn delete_removes_others_and_resets_the_default() {
        let store = store();
        save_profile(
            &store,
            ChatbotInput {
                id: Some("bot-c".into()),
                ..ChatbotInput::default()
            },
        )
        .unwrap();
        save_profile(
            &store,
            ChatbotInput {
                id: Some(DEFAULT_ID.into()),
                name: Some("Renamed".into()),
                ..ChatbotInput::default()
            },
        )
        .unwrap();
        delete_profile(&store, Some("bot-c")).unwrap();
        let list = list_profiles(&store).unwrap();
        assert!(list.iter().all(|p| p.id != "bot-c"));
        let reset = delete_profile(&store, Some(DEFAULT_ID)).unwrap();
        assert_eq!(reset.name, "Ask my transcripts");
        assert_eq!(
            find_profile(&store, None).unwrap().name,
            "Ask my transcripts"
        );
        // Unknown ids fall back to the default; saving an id again brings it back.
        assert_eq!(find_profile(&store, Some("bot-c")).unwrap().id, DEFAULT_ID);
        save_profile(
            &store,
            ChatbotInput {
                id: Some("bot-c".into()),
                ..ChatbotInput::default()
            },
        )
        .unwrap();
        assert_eq!(find_profile(&store, Some("bot-c")).unwrap().id, "bot-c");
    }

    #[test]
    fn new_ids_and_nested_profile_input() {
        let store = store();
        let nested = ChatbotInput {
            name: Some("Nested".into()),
            voice: Some("researcher".into()),
            ..ChatbotInput::default()
        };
        let input = ChatbotInput {
            name: Some("Explicit".into()),
            ..ChatbotInput::default()
        }
        .merged_over(nested);
        let saved = save_profile(&store, input).unwrap();
        assert!(saved.id.starts_with("bot-"));
        assert_eq!(saved.name, "Explicit");
        assert_eq!(saved.voice, "researcher");
    }
}
