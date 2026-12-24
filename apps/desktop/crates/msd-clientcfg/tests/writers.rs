//! Config writers against real-world fixtures, all inside a fake profile folder.
//! No test touches a real assistant config.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};

use msd_clientcfg::cli::claude_add_args;
use msd_clientcfg::detect::config_path;
use msd_clientcfg::testutil::scratch;
use msd_clientcfg::writer::{preview_change, record_vendor_flow, unregister_all_with};
use msd_clientcfg::{
    apply_claude_code, apply_merge, plan, undo, ApplyOptions, CfgError, ClientId, CommandRunner,
    Journal, Method, RunOutput, SystemRunner, UserDirs,
};

const BRIDGE: &str = r"C:\Users\Ann\AppData\Local\MuteScrollDesktop\bin\mutescroll-desktop-mcp.exe";

fn not_running() -> bool {
    false
}

fn running() -> bool {
    true
}

fn options() -> ApplyOptions {
    ApplyOptions {
        claude_running: not_running,
        ..ApplyOptions::default()
    }
}

struct Env {
    root: PathBuf,
    dirs: UserDirs,
    data: PathBuf,
}

impl Env {
    fn new(name: &str) -> Self {
        let root = scratch(name);
        let dirs = UserDirs::under(&root);
        let data = root.join("data");
        Self { root, dirs, data }
    }

    fn path(&self, client: ClientId) -> PathBuf {
        config_path(client, &self.dirs).unwrap()
    }

    fn write(&self, client: ClientId, bytes: &[u8]) -> PathBuf {
        let path = self.path(client);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    /// Every file under the scratch root must be inside it (nothing escapes the fake profile).
    fn assert_contained(&self) {
        fn walk(dir: &Path, root: &Path) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                assert!(path.starts_with(root));
                if path.is_dir() {
                    walk(&path, root);
                }
            }
        }
        walk(&self.root, &self.root);
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

const CODEX_FIXTURE: &str = "# ~/.codex/config.toml\nmodel = \"o4\"\napproval_policy = \"on-request\" # asked often\n\n[mcp_servers.github]\ncommand = \"npx\"\nargs = [\"-y\", \"@modelcontextprotocol/server-github\"]\nenv = { GITHUB_TOKEN = \"redacted\" }\n\n# profiles below\n[profiles.fast]\nmodel = \"mini\"\n";

#[test]
fn codex_merge_keeps_comments_and_undo_restores_the_bytes() {
    let env = Env::new("codex");
    let path = env.write(ClientId::Codex, CODEX_FIXTURE.as_bytes());
    let applied = apply_merge(ClientId::Codex, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
    assert!(applied.changed);
    assert!(applied.backup.is_some());
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("# profiles below"));
    assert!(text.contains("approval_policy = \"on-request\" # asked often"));
    assert!(text.contains("[mcp_servers.github]"));
    assert!(text.contains("[mcp_servers.mutescroll-library]"));
    assert!(text.contains(&format!("command = '{BRIDGE}'")));
    assert!(text.contains("startup_timeout_sec = 20"));
    assert!(text.contains("tool_timeout_sec = 60"));
    // Connecting again changes nothing.
    let again = apply_merge(ClientId::Codex, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
    assert!(!again.changed);
    assert_eq!(Journal::load(&env.data).for_client("codex").len(), 1);
    let outcome = undo(ClientId::Codex, &env.dirs, &env.data, &SystemRunner).unwrap();
    assert!(outcome.restored_backup);
    assert_eq!(fs::read_to_string(&path).unwrap(), CODEX_FIXTURE);
    assert!(Journal::load(&env.data).for_client("codex").is_empty());
    env.assert_contained();
}

/// The user adds a server of their own to the file after our Connect.
fn add_users_server(path: &Path) {
    let mut text = fs::read_to_string(path).unwrap();
    text.push_str("\n[mcp_servers.users-own-server]\ncommand = \"own.exe\"\n");
    fs::write(path, text).unwrap();
}

#[test]
fn a_reconnect_after_the_user_edited_a_file_we_created_never_deletes_it() {
    let env = Env::new("codex-created-reconnect");
    let path = env.path(ClientId::Codex);
    let first = apply_merge(ClientId::Codex, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
    assert!(first.changed);
    add_users_server(&path);
    let again = apply_merge(ClientId::Codex, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
    assert!(!again.changed);
    let outcome = undo(ClientId::Codex, &env.dirs, &env.data, &SystemRunner).unwrap();
    assert!(!outcome.deleted_file, "{outcome:?}");
    assert!(outcome.removed_entry, "{outcome:?}");
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("[mcp_servers.users-own-server]"), "{text}");
    assert!(!text.contains("mutescroll-library"), "{text}");
    env.assert_contained();
}

#[test]
fn a_reconnect_after_the_user_edited_the_file_never_restores_the_old_backup() {
    let env = Env::new("codex-existed-reconnect");
    let path = env.write(ClientId::Codex, b"model = \"o3\"\n");
    apply_merge(ClientId::Codex, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
    add_users_server(&path);
    apply_merge(ClientId::Codex, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
    let outcome = undo(ClientId::Codex, &env.dirs, &env.data, &SystemRunner).unwrap();
    assert!(!outcome.restored_backup, "{outcome:?}");
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("model = \"o3\""), "{text}");
    assert!(text.contains("[mcp_servers.users-own-server]"), "{text}");
    assert!(!text.contains("mutescroll-library"), "{text}");
}

#[test]
fn a_rewrite_after_the_user_edited_the_file_keeps_their_changes_on_undo() {
    let env = Env::new("codex-edited-rewrite");
    let path = env.write(ClientId::Codex, b"model = \"o3\"\n");
    apply_merge(ClientId::Codex, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
    add_users_server(&path);
    // A new bridge path (for example after a reinstall) makes the second Connect write again.
    let moved = r"D:\Apps\MuteScrollDesktop\bin\mutescroll-desktop-mcp.exe";
    let again = apply_merge(ClientId::Codex, moved, &env.dirs, &env.data, &options()).unwrap();
    assert!(again.changed);
    let outcome = undo(ClientId::Codex, &env.dirs, &env.data, &SystemRunner).unwrap();
    assert!(
        !outcome.restored_backup && !outcome.deleted_file,
        "{outcome:?}"
    );
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("[mcp_servers.users-own-server]"), "{text}");
    assert!(!text.contains("mutescroll-library"), "{text}");
}

#[test]
fn an_unchanged_file_we_created_is_still_deleted_after_a_reconnect_rewrite() {
    let env = Env::new("codex-created-rewrite");
    let path = env.path(ClientId::Codex);
    apply_merge(ClientId::Codex, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
    let moved = r"D:\Apps\MuteScrollDesktop\bin\mutescroll-desktop-mcp.exe";
    assert!(
        apply_merge(ClientId::Codex, moved, &env.dirs, &env.data, &options())
            .unwrap()
            .changed
    );
    let outcome = undo(ClientId::Codex, &env.dirs, &env.data, &SystemRunner).unwrap();
    assert!(outcome.deleted_file, "{outcome:?}");
    assert!(!path.exists());
}

#[test]
fn cursor_merge_keeps_bom_crlf_and_other_servers() {
    let env = Env::new("cursor");
    let fixture = "\u{FEFF}{\r\n  \"mcpServers\": {\r\n    \"filesystem\": {\r\n      \"command\": \"npx\",\r\n      \"args\": [\"-y\", \"@modelcontextprotocol/server-filesystem\", \"C:\\\\work\"]\r\n    }\r\n  }\r\n}\r\n";
    let path = env.write(ClientId::Cursor, fixture.as_bytes());
    apply_merge(ClientId::Cursor, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
    let bytes = fs::read(&path).unwrap();
    assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]), "BOM kept");
    let text = String::from_utf8(bytes[3..].to_vec()).unwrap();
    assert!(!text.replace("\r\n", "").contains('\n'), "CRLF kept");
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["mcpServers"]["filesystem"]["command"], "npx");
    let ours = &value["mcpServers"]["mutescroll-library"];
    assert_eq!(ours["type"], "stdio");
    assert_eq!(ours["command"], BRIDGE);
    assert_eq!(
        ours["args"],
        serde_json::json!(["stdio", "--managed-by=mutescroll-desktop"])
    );
    // The user edits the file after we connected: undo removes only our key.
    let edited = text.replace("\"npx\"", "\"pnpm\"");
    fs::write(&path, format!("\u{FEFF}{edited}")).unwrap();
    let outcome = undo(ClientId::Cursor, &env.dirs, &env.data, &SystemRunner).unwrap();
    assert!(outcome.removed_entry && !outcome.restored_backup);
    let after = fs::read_to_string(&path).unwrap();
    assert!(after.contains("\"pnpm\""));
    assert!(!after.contains("mutescroll-library"));
    assert_eq!(after, fixture.replace("\"npx\"", "\"pnpm\""));
}

#[test]
fn strict_json_with_comments_is_refused_and_left_untouched() {
    let env = Env::new("comments");
    let fixture = "{\n  // my servers\n  \"mcpServers\": {}\n}\n";
    let path = env.write(ClientId::Cursor, fixture.as_bytes());
    let error =
        apply_merge(ClientId::Cursor, BRIDGE, &env.dirs, &env.data, &options()).unwrap_err();
    assert!(matches!(error, CfgError::Parse(_)), "{error:?}");
    assert!(error.message().contains("nothing was changed"));
    assert_eq!(fs::read_to_string(&path).unwrap(), fixture);
    assert!(Journal::load(&env.data).entries.is_empty());
}

#[test]
fn vscode_jsonc_keeps_comments_and_trailing_commas() {
    let env = Env::new("vscode");
    let fixture = "{\n\t// Servers for this profile\n\t\"servers\": {\n\t\t\"memory\": {\"type\": \"stdio\", \"command\": \"npx\", \"args\": [\"-y\", \"x\"]},\n\t},\n\t\"inputs\": [],\n}\n";
    let path = env.write(ClientId::VsCode, fixture.as_bytes());
    apply_merge(ClientId::VsCode, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("// Servers for this profile"));
    assert!(
        text.contains("\t\t\"mutescroll-library\": {\n\t\t\t\"type\": \"stdio\","),
        "{text}"
    );
    assert!(text.contains("\"inputs\": [],"));
    undo(ClientId::VsCode, &env.dirs, &env.data, &SystemRunner).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), fixture);
}

#[test]
fn utf16_files_are_refused() {
    let env = Env::new("utf16");
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(
            "{\"mcpServers\": {}}"
                .encode_utf16()
                .flat_map(|u| u.to_le_bytes()),
        )
        .collect();
    let path = env.write(ClientId::ClaudeDesktop, &utf16);
    let error = apply_merge(
        ClientId::ClaudeDesktop,
        BRIDGE,
        &env.dirs,
        &env.data,
        &options(),
    )
    .unwrap_err();
    assert!(matches!(error, CfgError::Unsupported(_)));
    assert!(error.message().contains("UTF-16"));
    assert_eq!(fs::read(&path).unwrap(), utf16);
}

#[test]
fn very_large_files_merge_quickly() {
    let env = Env::new("large");
    let mut text = String::from("{\n  \"mcpServers\": {\n");
    for index in 0..40_000 {
        text.push_str(&format!(
            "    \"server-{index}\": {{\"command\": \"tool-{index}.exe\", \"args\": [\"--port\", \"{index}\"], \"env\": {{\"NOTE\": \"Ελληνικά κείμενο {index}\"}}}},\n"
        ));
    }
    text.push_str("    \"last\": {\"command\": \"x\"}\n  }\n}\n");
    assert!(text.len() > 4_000_000, "{}", text.len());
    let path = env.write(ClientId::Cursor, text.as_bytes());
    let started = std::time::Instant::now();
    apply_merge(ClientId::Cursor, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    let written = fs::read_to_string(&path).unwrap();
    assert!(written.starts_with(&text[..text.len() - 8]));
    let value: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(value["mcpServers"].as_object().unwrap().len(), 40_002);
    undo(ClientId::Cursor, &env.dirs, &env.data, &SystemRunner).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
}

#[test]
fn claude_desktop_waits_until_claude_has_quit() {
    let env = Env::new("claude-desktop");
    let opts = ApplyOptions {
        claude_running: running,
        ..ApplyOptions::default()
    };
    let error =
        apply_merge(ClientId::ClaudeDesktop, BRIDGE, &env.dirs, &env.data, &opts).unwrap_err();
    assert_eq!(error, CfgError::ClientRunning("Claude".into()));
    assert!(!env.path(ClientId::ClaudeDesktop).exists());
    let applied = apply_merge(
        ClientId::ClaudeDesktop,
        BRIDGE,
        &env.dirs,
        &env.data,
        &options(),
    )
    .unwrap();
    assert!(applied.backup.is_none(), "new file, nothing to back up");
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(env.path(ClientId::ClaudeDesktop)).unwrap())
            .unwrap();
    assert_eq!(value["mcpServers"]["mutescroll-library"]["command"], BRIDGE);
    assert!(value["mcpServers"]["mutescroll-library"]
        .get("type")
        .is_none());
    let outcome = undo(ClientId::ClaudeDesktop, &env.dirs, &env.data, &SystemRunner).unwrap();
    assert!(outcome.deleted_file);
    assert!(!env.path(ClientId::ClaudeDesktop).exists());
}

#[test]
fn foreign_entries_need_confirmation() {
    let env = Env::new("foreign");
    let fixture = "{\"mcpServers\": {\"mutescroll-library\": {\"command\": \"someone-else.exe\"}}}";
    let path = env.write(ClientId::Cursor, fixture.as_bytes());
    let error =
        apply_merge(ClientId::Cursor, BRIDGE, &env.dirs, &env.data, &options()).unwrap_err();
    assert!(matches!(error, CfgError::ForeignEntry(_)));
    assert_eq!(fs::read_to_string(&path).unwrap(), fixture);
    let confirmed = ApplyOptions {
        replace_foreign: true,
        ..options()
    };
    apply_merge(ClientId::Cursor, BRIDGE, &env.dirs, &env.data, &confirmed).unwrap();
    assert!(fs::read_to_string(&path)
        .unwrap()
        .contains("--managed-by=mutescroll-desktop"));
}

#[test]
fn read_only_files_are_never_forced() {
    let env = Env::new("readonly");
    let path = env.write(ClientId::Codex, b"model = \"o4\"\n");
    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&path, perms.clone()).unwrap();
    let error = apply_merge(ClientId::Codex, BRIDGE, &env.dirs, &env.data, &options()).unwrap_err();
    assert!(matches!(error, CfgError::ReadOnly(_)));
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(&path, perms).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "model = \"o4\"\n");
}

#[test]
fn writes_only_under_the_supplied_directory() {
    let env = Env::new("contained");
    for client in [
        ClientId::Codex,
        ClientId::Cursor,
        ClientId::VsCode,
        ClientId::ClaudeDesktop,
    ] {
        let applied = apply_merge(client, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
        let path = PathBuf::from(applied.path.unwrap());
        assert!(path.starts_with(&env.root), "{}", path.display());
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("mutescroll-library"));
        // JSON escapes backslashes; TOML keeps a literal string.
        assert!(text.contains(BRIDGE) || text.contains(&BRIDGE.replace('\\', "\\\\")));
    }
    env.assert_contained();
}

#[test]
fn plans_show_the_exact_change() {
    let env = Env::new("plans");
    let claude = plan(ClientId::ClaudeCode, BRIDGE, &env.dirs);
    assert_eq!(claude.method, Method::Cli);
    assert!(claude
        .entry
        .starts_with("claude mcp add --scope user --transport stdio mutescroll-library -- "));
    assert!(!claude.entry.contains(".claude.json"));
    let cursor = plan(ClientId::Cursor, BRIDGE, &env.dirs);
    assert_eq!(cursor.method, Method::Deeplink);
    assert!(cursor.url.as_deref().unwrap().starts_with(
        "cursor://anysphere.cursor-deeplink/mcp/install?name=mutescroll-library&config="
    ));
    let vscode = plan(ClientId::VsCode, BRIDGE, &env.dirs);
    assert!(vscode
        .url
        .as_deref()
        .unwrap()
        .starts_with("vscode:mcp/install?%7B%22name%22%3A%22mutescroll-library%22"));
    let desktop = plan(ClientId::ClaudeDesktop, BRIDGE, &env.dirs);
    assert_eq!(desktop.method, Method::Bundle);
    let codex = plan(ClientId::Codex, BRIDGE, &env.dirs);
    assert!(codex.entry.starts_with("[mcp_servers.mutescroll-library]"));
    env.write(ClientId::Codex, CODEX_FIXTURE.as_bytes());
    let (before, after) = preview_change(ClientId::Codex, BRIDGE, &env.dirs).unwrap();
    assert_eq!(before, CODEX_FIXTURE);
    assert!(
        after.contains("[mcp_servers.mutescroll-library]") && after.contains("# profiles below")
    );
    assert_eq!(
        msd_clientcfg::tomledit::remove_entry(&after)
            .unwrap()
            .unwrap(),
        CODEX_FIXTURE
    );
    assert_eq!(
        fs::read_to_string(env.path(ClientId::Codex)).unwrap(),
        CODEX_FIXTURE,
        "preview writes nothing"
    );
}

/// Records calls; `mcp get` answers "not found" until `mcp add` ran.
#[derive(Default)]
struct FakeClaude {
    calls: RefCell<Vec<Vec<String>>>,
    added: RefCell<Option<Vec<String>>>,
}

impl CommandRunner for FakeClaude {
    fn run(&self, _program: &Path, args: &[String]) -> Result<RunOutput, String> {
        self.calls.borrow_mut().push(args.to_vec());
        let ok = |stdout: String| {
            Ok(RunOutput {
                success: true,
                stdout,
                stderr: String::new(),
            })
        };
        match args.get(1).map(String::as_str) {
            Some("get") => match self.added.borrow().as_ref() {
                Some(added) => ok(added.join(" ")),
                None => Ok(RunOutput {
                    success: false,
                    stdout: String::new(),
                    stderr: "No MCP server found".into(),
                }),
            },
            Some("add") => {
                *self.added.borrow_mut() = Some(args.to_vec());
                ok("Added stdio MCP server".into())
            }
            Some("remove") => {
                *self.added.borrow_mut() = None;
                ok("Removed".into())
            }
            _ => Err("unexpected".into()),
        }
    }
}

#[test]
fn claude_code_uses_its_cli_and_undo_removes_it() {
    let env = Env::new("claude-code");
    let claude = env.root.join("claude.exe");
    let fake = FakeClaude::default();
    apply_claude_code(BRIDGE, &claude, &env.data, &fake, false).unwrap();
    assert_eq!(fake.calls.borrow()[1], claude_add_args(BRIDGE));
    // Reconnect: get finds our entry (with marker), removes it, adds again.
    apply_claude_code(BRIDGE, &claude, &env.data, &fake, false).unwrap();
    let methods: Vec<String> = fake.calls.borrow().iter().map(|c| c[1].clone()).collect();
    assert_eq!(methods, ["get", "add", "get", "remove", "add"]);
    undo(ClientId::ClaudeCode, &env.dirs, &env.data, &fake).unwrap();
    assert!(fake.added.borrow().is_none());
    assert_eq!(fake.calls.borrow().last().unwrap()[1], "remove");
}

#[test]
fn claude_code_refuses_to_replace_an_entry_it_did_not_write() {
    let env = Env::new("claude-foreign");
    let fake = FakeClaude::default();
    *fake.added.borrow_mut() = Some(vec!["someone-else.exe".into()]);
    let error = apply_claude_code(
        BRIDGE,
        &env.root.join("claude.exe"),
        &env.data,
        &fake,
        false,
    )
    .unwrap_err();
    assert!(matches!(error, CfgError::ForeignEntry(_)));
}

#[cfg(windows)]
#[test]
fn claude_code_through_a_real_process_with_a_fake_cli() {
    let env = Env::new("claude-cmd");
    let bin = env.root.join("npm");
    fs::create_dir_all(&bin).unwrap();
    let log = bin.join("calls.log");
    let script =
        "@echo off\r\necho %*>>\"%~dp0calls.log\"\r\nif \"%2\"==\"get\" exit /b 1\r\nexit /b 0\r\n";
    fs::write(bin.join("claude.cmd"), script).unwrap();
    let mut dirs = env.dirs.clone();
    dirs.path = vec![bin.clone()];
    let claude = msd_clientcfg::find_claude(&dirs).unwrap();
    apply_claude_code(BRIDGE, &claude, &env.data, &SystemRunner, false).unwrap();
    let calls = fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines[0].trim(), "mcp get mutescroll-library");
    assert!(
        lines[1].starts_with("mcp add --scope user --transport stdio mutescroll-library -- "),
        "{}",
        lines[1]
    );
    assert!(lines[1].contains("mutescroll-desktop-mcp.exe"));
    // cmd.exe shows the quoting Rust adds for batch files; the shim passes it on unchanged.
    assert!(
        lines[1].contains("--managed-by=mutescroll-desktop"),
        "{}",
        lines[1]
    );
    undo(ClientId::ClaudeCode, &dirs, &env.data, &SystemRunner).unwrap();
    let calls = fs::read_to_string(&log).unwrap();
    assert_eq!(
        calls.lines().last().unwrap().trim(),
        "mcp remove --scope user mutescroll-library"
    );
}

#[test]
fn unregister_removes_every_entry_we_added_and_nothing_else() {
    let env = Env::new("unregister");
    env.write(ClientId::Codex, CODEX_FIXTURE.as_bytes());
    let cursor_fixture = "{\"mcpServers\": {\"keep\": {\"command\": \"k\"}}}";
    env.write(ClientId::Cursor, cursor_fixture.as_bytes());
    apply_merge(ClientId::Codex, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
    apply_merge(ClientId::Cursor, BRIDGE, &env.dirs, &env.data, &options()).unwrap();
    // VS Code got our entry through its own install link (not journaled).
    env.write(
        ClientId::VsCode,
        format!("{{\"servers\": {{\"mutescroll-library\": {{\"type\": \"stdio\", \"command\": \"{}\", \"args\": [\"stdio\", \"--managed-by=mutescroll-desktop\"]}}, \"other\": {{}}}}}}", BRIDGE.replace('\\', "\\\\")).as_bytes(),
    );
    let fake = FakeClaude::default();
    apply_claude_code(
        BRIDGE,
        &env.root.join("claude.exe"),
        &env.data,
        &fake,
        false,
    )
    .unwrap();
    let report = unregister_all_with(&env.data, &env.dirs, &fake);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let mut removed = report.removed.clone();
    removed.sort();
    assert_eq!(removed, ["claude-code", "codex", "cursor", "vscode"]);
    assert_eq!(
        fs::read_to_string(env.path(ClientId::Codex)).unwrap(),
        CODEX_FIXTURE
    );
    assert_eq!(
        fs::read_to_string(env.path(ClientId::Cursor)).unwrap(),
        cursor_fixture
    );
    let vscode = fs::read_to_string(env.path(ClientId::VsCode)).unwrap();
    assert!(!vscode.contains("mutescroll-library") && vscode.contains("\"other\""));
    assert!(fake.added.borrow().is_none());
    assert!(Journal::load(&env.data).entries.is_empty());
    let second = unregister_all_with(&env.data, &env.dirs, &fake);
    assert!(second.removed.is_empty());
    assert!(second.render().contains("no MuteScroll Desktop entries"));
}

#[test]
fn links_opened_for_the_assistant_are_journaled_and_cleaned_up() {
    let env = Env::new("vendor-flow");
    let url = msd_clientcfg::writer::cursor_deeplink(BRIDGE);
    record_vendor_flow(ClientId::Cursor, &url, BRIDGE, &env.data).unwrap();
    assert_eq!(
        Journal::load(&env.data).for_client("cursor")[0].method,
        "link"
    );
    // Cursor wrote our entry itself after the user confirmed.
    env.write(
        ClientId::Cursor,
        format!("{{\"mcpServers\": {{\"mutescroll-library\": {{\"type\": \"stdio\", \"command\": \"{}\", \"args\": [\"stdio\", \"--managed-by=mutescroll-desktop\"]}}}}}}", BRIDGE.replace('\\', "\\\\")).as_bytes(),
    );
    let outcome = undo(ClientId::Cursor, &env.dirs, &env.data, &SystemRunner).unwrap();
    assert!(outcome.removed_entry);
    assert_eq!(
        fs::read_to_string(env.path(ClientId::Cursor)).unwrap(),
        "{\"mcpServers\": {}}"
    );
    assert!(Journal::load(&env.data).entries.is_empty());
}
