//! The client catalog that ships inside the app (`resources/clients.default.json`).
//!
//! It names each assistant, its preferred connect method, the fallback, the config file a merge
//! edits and the `clientInfo.name` values it sends. The compiled-in writers stay the source of
//! truth; a test keeps the shipped file in step with them, so the catalog can never point at a
//! method or a file the writers do not use.

use serde::Deserialize;

use crate::writer::{ClientId, Method};
use crate::{CfgError, BRIDGE_FILE_NAME, MANAGED_BY, MARKER_ARG, SERVER_KEY};

pub const DEFAULT_CATALOG: &str = include_str!("../../../resources/clients.default.json");

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Catalog {
    pub version: u32,
    pub server_key: String,
    pub display_name: String,
    pub managed_by: String,
    pub bridge: String,
    pub args: Vec<String>,
    pub clients: Vec<CatalogClient>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CatalogClient {
    pub id: String,
    pub label: String,
    /// `cli`, `file_merge`, `deeplink` or `bundle`.
    pub method: String,
    /// `file_merge` when the assistant's own flow cannot be used.
    pub fallback: Option<String>,
    /// The command line shown for CLI connects (`<bridge>` is replaced with the bridge path).
    pub command: Option<String>,
    /// The config file a merge edits, with `%USERPROFILE%` or `%APPDATA%`.
    pub config_hint: Option<String>,
    pub client_info_names: Vec<String>,
}

impl Catalog {
    pub fn parse(text: &str) -> Result<Self, CfgError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        serde_json::from_str(text).map_err(|e| CfgError::Parse(e.to_string()))
    }

    /// The catalog compiled into this build.
    pub fn default_catalog() -> Self {
        Self::parse(DEFAULT_CATALOG).expect("resources/clients.default.json parses")
    }

    pub fn client(&self, id: ClientId) -> Option<&CatalogClient> {
        self.clients.iter().find(|c| c.id == id.as_str())
    }

    /// Problems that make the catalog disagree with the compiled-in writers. Empty when it
    /// agrees.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.server_key != SERVER_KEY {
            out.push(format!("server_key is {}", self.server_key));
        }
        if self.display_name != "MuteScroll Desktop" {
            out.push(format!("display_name is {}", self.display_name));
        }
        if self.managed_by != MANAGED_BY {
            out.push(format!("managed_by is {}", self.managed_by));
        }
        if self.bridge != BRIDGE_FILE_NAME {
            out.push(format!("bridge is {}", self.bridge));
        }
        if self.args != ["stdio", MARKER_ARG] {
            out.push(format!("args are {:?}", self.args));
        }
        let ids: Vec<&str> = self.clients.iter().map(|c| c.id.as_str()).collect();
        let expected: Vec<&str> = ClientId::ALL.iter().map(|c| c.as_str()).collect();
        if ids != expected {
            out.push(format!("clients are {ids:?}, expected {expected:?}"));
        }
        for id in ClientId::ALL {
            let Some(entry) = self.client(id) else {
                continue;
            };
            if entry.label != id.label() {
                out.push(format!("{}: label {}", entry.id, entry.label));
            }
            if entry.method != method_name(preferred_method(id)) {
                out.push(format!("{}: method {}", entry.id, entry.method));
            }
            let fallback = match preferred_method(id) {
                Method::Deeplink | Method::Bundle => Some("file_merge"),
                _ => None,
            };
            if entry.fallback.as_deref() != fallback {
                out.push(format!("{}: fallback {:?}", entry.id, entry.fallback));
            }
            let names: Vec<&str> = entry.client_info_names.iter().map(String::as_str).collect();
            if names != id.client_info_names() {
                out.push(format!("{}: client_info_names {names:?}", entry.id));
            }
            if (id == ClientId::ClaudeCode) != entry.command.is_some() {
                out.push(format!("{}: command {:?}", entry.id, entry.command));
            }
            if (id == ClientId::ClaudeCode) == entry.config_hint.is_some() {
                out.push(format!("{}: config_hint {:?}", entry.id, entry.config_hint));
            }
        }
        out
    }
}

/// The method Connect uses first for each assistant (see `writer::plan`).
pub fn preferred_method(client: ClientId) -> Method {
    match client {
        ClientId::ClaudeCode => Method::Cli,
        ClientId::Codex => Method::FileMerge,
        ClientId::Cursor | ClientId::VsCode => Method::Deeplink,
        ClientId::ClaudeDesktop => Method::Bundle,
    }
}

pub fn method_name(method: Method) -> &'static str {
    match method {
        Method::Cli => "cli",
        Method::FileMerge => "file_merge",
        Method::Deeplink => "deeplink",
        Method::Bundle => "bundle",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::plan;
    use crate::UserDirs;

    #[test]
    fn shipped_catalog_agrees_with_the_writers() {
        let catalog = Catalog::default_catalog();
        assert_eq!(catalog.problems(), Vec::<String>::new());
        let dirs = UserDirs::under(std::path::Path::new(r"C:\fake"));
        for id in ClientId::ALL {
            assert_eq!(
                plan(id, r"C:\b\mutescroll-desktop-mcp.exe", &dirs).method,
                preferred_method(id),
                "{id:?}"
            );
        }
        let claude = catalog.client(ClientId::ClaudeCode).unwrap();
        let shown = claude
            .command
            .as_deref()
            .unwrap()
            .replace("<bridge>", r"C:\b\mutescroll-desktop-mcp.exe");
        assert_eq!(
            shown,
            crate::cli::claude_add_display(r"C:\b\mutescroll-desktop-mcp.exe")
        );
    }

    #[test]
    fn catalog_hints_name_the_files_the_writers_edit() {
        let catalog = Catalog::default_catalog();
        let dirs = UserDirs::under(std::path::Path::new(r"C:\fake"));
        for id in ClientId::ALL {
            let hint = catalog.client(id).unwrap().config_hint.clone();
            let path = crate::detect::config_path(id, &dirs);
            let (Some(hint), Some(path)) = (hint, path) else {
                continue;
            };
            let resolved = hint
                .replace("%USERPROFILE%", &dirs.home.display().to_string())
                .replace("%APPDATA%", &dirs.appdata.display().to_string());
            assert_eq!(resolved, path.display().to_string(), "{id:?}");
        }
    }

    #[test]
    fn a_catalog_that_disagrees_is_reported() {
        let mut catalog = Catalog::default_catalog();
        catalog.clients[1].method = "cli".into();
        catalog.server_key = "mutescroll".into();
        let problems = catalog.problems();
        assert!(problems.iter().any(|p| p.contains("codex: method cli")));
        assert!(problems.iter().any(|p| p.contains("server_key")));
        assert!(Catalog::parse("{").is_err());
    }
}
