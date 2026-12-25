//! Compiled-in component manifest (`resources/components.toml`).
//! A remote manifest may add mirrors later; it can never change a hash.

use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const RUNTIME_ID: &str = "runtime";
pub const EMBED_ID: &str = "embed";
/// The starter answer model. The UI calls this row "answers".
pub const STARTER_ID: &str = "answers";
/// The ranking model: search and answers work without it.
pub const RERANK_ID: &str = "rerank";

/// The pinned manifest shipped inside the app.
pub const COMPILED_MANIFEST: &str = include_str!("../../../resources/components.toml");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Runtime,
    Embed,
    Chat,
    Rerank,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A single file used as is (GGUF model).
    Model,
    /// A zip archive extracted into `install_dir`.
    Zip,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Component {
    pub id: String,
    pub role: Role,
    pub name: String,
    #[serde(default)]
    pub purpose: String,
    pub version: String,
    #[serde(default)]
    pub model_name: Option<String>,
    pub file: String,
    pub kind: Kind,
    #[serde(default)]
    pub install_dir: Option<String>,
    pub size: u64,
    pub sha256: String,
    pub license: String,
    #[serde(default)]
    pub license_url: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    pub urls: Vec<String>,
    #[serde(default)]
    pub requires_vc_runtime: Vec<String>,
    #[serde(default)]
    pub executable: Option<String>,
    #[serde(default)]
    pub dim: Option<usize>,
    #[serde(default)]
    pub pooling: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    #[serde(rename = "component")]
    pub components: Vec<Component>,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::parse_with(text, false)
    }

    /// `allow_loopback_http` lets tests point components at a local `http://127.0.0.1` server.
    pub fn parse_with(text: &str, allow_loopback_http: bool) -> Result<Self, String> {
        let manifest: Manifest =
            toml::from_str(text).map_err(|e| format!("components manifest: {e}"))?;
        manifest.validate(allow_loopback_http)?;
        Ok(manifest)
    }

    /// The manifest compiled into this build.
    pub fn compiled() -> Self {
        Self::parse(COMPILED_MANIFEST).expect("compiled components.toml is valid")
    }

    pub fn get(&self, id: &str) -> Option<&Component> {
        self.components.iter().find(|c| c.id == id)
    }

    pub fn by_role(&self, role: Role) -> Option<&Component> {
        self.components.iter().find(|c| c.role == role)
    }

    pub fn total_size(&self) -> u64 {
        self.components.iter().map(|c| c.size).sum()
    }

    fn validate(&self, allow_loopback_http: bool) -> Result<(), String> {
        if self.schema != 1 {
            return Err(format!("unsupported manifest schema {}", self.schema));
        }
        let mut seen = std::collections::BTreeSet::new();
        for c in &self.components {
            if !seen.insert(c.id.as_str()) {
                return Err(format!("duplicate component id {}", c.id));
            }
            if c.sha256.len() != 64 || !c.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(format!("{}: sha256 must be 64 hex characters", c.id));
            }
            if c.size == 0 {
                return Err(format!("{}: size must be set", c.id));
            }
            if c.urls.is_empty() {
                return Err(format!("{}: at least one url is required", c.id));
            }
            for url in &c.urls {
                let loopback = allow_loopback_http && url.starts_with("http://127.0.0.1:");
                if !url.starts_with("https://") && !loopback {
                    return Err(format!("{}: only https urls are allowed", c.id));
                }
            }
            if !is_safe_file_name(&c.file) {
                return Err(format!("{}: file name must be a plain ASCII name", c.id));
            }
            if c.kind == Kind::Zip && c.install_dir.is_none() {
                return Err(format!("{}: zip components need install_dir", c.id));
            }
            if let Some(dir) = &c.install_dir {
                if dir.split('/').any(|part| part.is_empty() || part == "..") {
                    return Err(format!("{}: install_dir must be relative", c.id));
                }
            }
        }
        Ok(())
    }
}

/// Plain ASCII file name: no separators, no drive letters, no parent references.
pub fn is_safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Where a component lives inside the components folder.
#[derive(Debug, Clone)]
pub struct Layout {
    pub root: PathBuf,
}

impl Layout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn downloads_dir(&self) -> PathBuf {
        self.root.join("downloads")
    }

    pub fn models_dir(&self) -> PathBuf {
        self.root.join("models")
    }

    /// The verified downloaded file (the zip itself for runtime archives).
    pub fn file_path(&self, c: &Component) -> PathBuf {
        match c.kind {
            Kind::Model => self.models_dir().join(&c.file),
            Kind::Zip => self.downloads_dir().join(&c.file),
        }
    }

    pub fn part_path(&self, c: &Component) -> PathBuf {
        self.downloads_dir().join(format!("{}.part", c.id))
    }

    pub fn install_dir(&self, c: &Component) -> Option<PathBuf> {
        c.install_dir
            .as_ref()
            .map(|dir| join_relative(&self.root, dir))
    }

    /// The program inside an installed archive (for example `llama-server.exe`).
    pub fn executable(&self, c: &Component) -> Option<PathBuf> {
        let dir = self.install_dir(c)?;
        c.executable.as_ref().map(|exe| dir.join(exe))
    }
}

fn join_relative(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |acc, part| acc.join(part))
}

pub fn known_ids() -> [&'static str; 4] {
    [RUNTIME_ID, EMBED_ID, STARTER_ID, RERANK_ID]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_manifest_pins_the_four_approved_files() {
        let m = Manifest::compiled();
        assert_eq!(m.components.len(), 4);
        let runtime = m.get(RUNTIME_ID).unwrap();
        assert_eq!(runtime.kind, Kind::Zip);
        assert!(runtime.file.contains("vulkan-x64"));
        assert_eq!(runtime.version, "b13465");
        assert_eq!(runtime.requires_vc_runtime.len(), 3);
        assert_eq!(runtime.executable.as_deref(), Some("llama-server.exe"));
        let embed = m.by_role(Role::Embed).unwrap();
        assert_eq!(embed.id, EMBED_ID);
        assert!(embed.file.ends_with("Q8_0.gguf"));
        assert!(embed.size > 300_000_000 && embed.size < 320_000_000);
        assert_eq!(embed.dim, Some(768));
        let chat = m.by_role(Role::Chat).unwrap();
        assert_eq!(chat.id, STARTER_ID);
        assert!(chat.file.ends_with("Q4_K_M.gguf"));
        assert!(chat.size > 1_200_000_000 && chat.size < 1_400_000_000);
        // The ranking model downloads last: nothing waits for it.
        let rerank = m.by_role(Role::Rerank).unwrap();
        assert_eq!(rerank.id, RERANK_ID);
        assert_eq!(rerank.size, 164_358_208);
        assert_eq!(m.components.last().map(|c| c.role), Some(Role::Rerank));
        for c in &m.components {
            assert!(c.urls.iter().all(|u| u.starts_with("https://")));
            if c.role != Role::Runtime {
                // Hugging Face files are pinned to a commit, never `main`.
                assert!(c.urls[0].contains("/resolve/"));
                assert!(!c.urls[0].contains("/resolve/main/"));
            }
        }
        assert_eq!(known_ids(), [RUNTIME_ID, EMBED_ID, STARTER_ID, RERANK_ID]);
    }

    #[test]
    fn rejects_bad_hashes_and_paths() {
        let bad = r#"
schema = 1
[[component]]
id = "x"
role = "embed"
name = "x"
version = "1"
file = "..\\evil.gguf"
kind = "model"
size = 1
sha256 = "00"
license = "MIT"
urls = ["https://example.invalid/x"]
"#;
        assert!(Manifest::parse(bad).is_err());
        assert!(!is_safe_file_name("a/b"));
        assert!(!is_safe_file_name("C:evil"));
        assert!(is_safe_file_name("Qwen3.5-2B-Q4_K_M.gguf"));
    }

    #[test]
    fn layout_keeps_parts_beside_models() {
        let m = Manifest::compiled();
        let layout = Layout::new(r"D:\msd-dev-data\components");
        let chat = m.get(STARTER_ID).unwrap();
        assert!(layout
            .file_path(chat)
            .ends_with(r"models\Qwen3.5-2B-Q4_K_M.gguf"));
        assert!(layout.part_path(chat).ends_with(r"downloads\answers.part"));
        let runtime = m.get(RUNTIME_ID).unwrap();
        assert!(layout
            .executable(runtime)
            .unwrap()
            .ends_with(r"runtime\llama-b13465\llama-server.exe"));
    }
}
