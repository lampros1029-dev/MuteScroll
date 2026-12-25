//! Comment-preserving Codex `config.toml` merge with `toml_edit`.
//! Adds `[mcp_servers.mutescroll-library]` with `command` (a TOML literal string, so Windows
//! backslashes stay as typed), `args`, `startup_timeout_sec = 20` and `tool_timeout_sec = 60`.

use toml_edit::{Array, DocumentMut, Item, Table, Value};

use crate::{CfgError, MARKER_ARG, SERVER_KEY};

pub const STARTUP_TIMEOUT_SEC: i64 = 20;
pub const TOOL_TIMEOUT_SEC: i64 = 60;

fn parse(text: &str) -> Result<DocumentMut, CfgError> {
    text.parse::<DocumentMut>().map_err(|e| {
        CfgError::Parse(
            e.to_string()
                .lines()
                .next()
                .unwrap_or("TOML error")
                .to_string(),
        )
    })
}

/// `'C:\path'` when the path can be a literal string, else a basic string.
fn path_value(path: &str) -> Value {
    if !path.contains('\'') && !path.contains('\n') && !path.contains('\r') {
        if let Ok(doc) = format!("v = '{path}'").parse::<DocumentMut>() {
            if let Some(value) = doc["v"].as_value() {
                let mut value = value.clone();
                value.decor_mut().set_prefix(" ");
                return value;
            }
        }
    }
    Value::from(path)
}

fn args_value() -> Value {
    let mut args = Array::new();
    args.push("stdio");
    args.push(MARKER_ARG);
    Value::Array(args)
}

fn has_marker(table: &Table) -> bool {
    table
        .get("args")
        .and_then(Item::as_array)
        .map(|args| args.iter().any(|a| a.as_str() == Some(MARKER_ARG)))
        .unwrap_or(false)
}

/// The text block a new entry adds (for "Show what will change").
pub fn entry_preview(bridge: &str) -> String {
    let doc = set_entry("", bridge, true).unwrap_or_default();
    doc.trim().to_string()
}

/// Adds or updates our entry. `replace_foreign` allows replacing an entry with our key that
/// lacks our marker.
pub fn set_entry(text: &str, bridge: &str, replace_foreign: bool) -> Result<String, CfgError> {
    let mut doc = parse(text)?;
    if !doc.contains_key("mcp_servers") {
        let mut servers = Table::new();
        servers.set_implicit(true);
        doc.insert("mcp_servers", Item::Table(servers));
    }
    let servers = doc["mcp_servers"].as_table_mut().ok_or_else(|| {
        CfgError::Unsupported("mcp_servers in config.toml is written inline.".into())
    })?;
    match servers.get_mut(SERVER_KEY) {
        Some(item) => {
            let table = item.as_table_mut().ok_or_else(|| {
                CfgError::Unsupported(
                    "The mutescroll-library entry in config.toml is written inline.".into(),
                )
            })?;
            if !has_marker(table) && !replace_foreign {
                return Err(CfgError::ForeignEntry("config.toml".into()));
            }
            table["command"] = Item::Value(path_value(bridge));
            table["args"] = Item::Value(args_value());
            table["startup_timeout_sec"] = toml_edit::value(STARTUP_TIMEOUT_SEC);
            table["tool_timeout_sec"] = toml_edit::value(TOOL_TIMEOUT_SEC);
        }
        None => {
            let mut table = Table::new();
            table.insert("command", Item::Value(path_value(bridge)));
            table.insert("args", Item::Value(args_value()));
            table.insert("startup_timeout_sec", toml_edit::value(STARTUP_TIMEOUT_SEC));
            table.insert("tool_timeout_sec", toml_edit::value(TOOL_TIMEOUT_SEC));
            servers.insert(SERVER_KEY, Item::Table(table));
        }
    }
    let out = doc.to_string();
    verify(text, &out, true)?;
    Ok(out)
}

/// Removes our entry. `Ok(None)` when it is not there.
pub fn remove_entry(text: &str) -> Result<Option<String>, CfgError> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let mut doc = parse(text)?;
    let Some(servers) = doc.get_mut("mcp_servers").and_then(Item::as_table_like_mut) else {
        return Ok(None);
    };
    if servers.remove(SERVER_KEY).is_none() {
        return Ok(None);
    }
    let out = doc.to_string();
    verify(text, &out, false)?;
    Ok(Some(out))
}

/// Our entry's `command` and whether it carries our marker.
pub fn current_entry(text: &str) -> Result<Option<(String, bool)>, CfgError> {
    let doc = parse(text)?;
    let Some(table) = doc
        .get("mcp_servers")
        .and_then(Item::as_table_like)
        .and_then(|s| s.get(SERVER_KEY))
    else {
        return Ok(None);
    };
    let command = table
        .get("command")
        .and_then(Item::as_str)
        .unwrap_or_default()
        .to_string();
    let marker = table
        .get("args")
        .and_then(Item::as_array)
        .map(|args| args.iter().any(|a| a.as_str() == Some(MARKER_ARG)))
        .unwrap_or(false);
    Ok(Some((command, marker)))
}

/// Everything except our entry must be unchanged (compared item by item, comments included).
fn verify(before: &str, after: &str, added: bool) -> Result<(), CfgError> {
    let before = parse(before)?;
    let after = parse(after)
        .map_err(|e| CfgError::Parse(format!("edit produced invalid TOML: {}", e.message())))?;
    for (key, item) in before.iter() {
        if key == "mcp_servers" {
            continue;
        }
        if after.get(key).map(|i| i.to_string()) != Some(item.to_string()) {
            return Err(CfgError::Parse(format!("the edit changed {key}")));
        }
    }
    let before_servers = before.get("mcp_servers").and_then(Item::as_table_like);
    let after_servers = after.get("mcp_servers").and_then(Item::as_table_like);
    if let Some(servers) = before_servers {
        for (key, item) in servers.iter() {
            if key == SERVER_KEY {
                continue;
            }
            let kept = after_servers
                .and_then(|s| s.get(key))
                .map(|i| i.to_string());
            if kept != Some(item.to_string()) {
                return Err(CfgError::Parse(format!(
                    "the edit changed mcp_servers.{key}"
                )));
            }
        }
    }
    let ours = after_servers.and_then(|s| s.get(SERVER_KEY)).is_some();
    if ours != added {
        return Err(CfgError::Parse("the entry was not written".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRIDGE: &str =
        r"C:\Users\Ann\AppData\Local\MuteScrollDesktop\bin\mutescroll-desktop-mcp.exe";

    #[test]
    fn adds_a_table_and_keeps_comments_and_other_servers() {
        let text = "# Codex settings\nmodel = \"gpt\" # keep me\n\n[mcp_servers.other]\ncommand = \"npx\"\nargs = [\"-y\", \"x\"] # trailing\n";
        let out = set_entry(text, BRIDGE, false).unwrap();
        assert!(out.starts_with(text), "{out}");
        assert!(out.contains("[mcp_servers.mutescroll-library]\ncommand = 'C:\\Users\\Ann\\AppData\\Local\\MuteScrollDesktop\\bin\\mutescroll-desktop-mcp.exe'\n"), "{out}");
        assert!(out.contains("args = [\"stdio\", \"--managed-by=mutescroll-desktop\"]"));
        assert!(out.contains("startup_timeout_sec = 20\ntool_timeout_sec = 60"));
        let (command, marker) = current_entry(&out).unwrap().unwrap();
        assert_eq!(command, BRIDGE);
        assert!(marker);
        let back = remove_entry(&out).unwrap().unwrap();
        assert_eq!(back.trim_end(), text.trim_end());
    }

    #[test]
    fn empty_file_gets_one_table_without_an_empty_header() {
        let out = set_entry("", BRIDGE, false).unwrap();
        assert!(out.starts_with("[mcp_servers.mutescroll-library]"), "{out}");
        assert!(!out.contains("[mcp_servers]\n"));
        assert_eq!(entry_preview(BRIDGE), out.trim());
    }

    #[test]
    fn updates_in_place_and_refuses_foreign_entries() {
        let ours = set_entry("", r"C:\old\mutescroll-desktop-mcp.exe", false).unwrap();
        let with_env = format!("{ours}env = {{ A = \"1\" }}\n");
        let updated = set_entry(&with_env, BRIDGE, false).unwrap();
        assert!(updated.contains("env = { A = \"1\" }"));
        assert_eq!(current_entry(&updated).unwrap().unwrap().0, BRIDGE);
        let foreign = "[mcp_servers.mutescroll-library]\ncommand = \"other.exe\"\n";
        assert!(matches!(
            set_entry(foreign, BRIDGE, false),
            Err(CfgError::ForeignEntry(_))
        ));
        assert!(set_entry(foreign, BRIDGE, true).is_ok());
    }

    #[test]
    fn quotes_paths_with_apostrophes_and_refuses_bad_files() {
        let out = set_entry("", r"C:\Users\O'Brien\b.exe", false).unwrap();
        assert_eq!(
            current_entry(&out).unwrap().unwrap().0,
            r"C:\Users\O'Brien\b.exe",
            "{out}"
        );
        assert!(matches!(
            set_entry("model = ", BRIDGE, false),
            Err(CfgError::Parse(_))
        ));
        assert!(matches!(
            set_entry("mcp_servers = { a = 1 }\n", BRIDGE, false),
            Err(CfgError::Unsupported(_))
        ));
        assert_eq!(remove_entry("model = 1\n").unwrap(), None);
    }
}
