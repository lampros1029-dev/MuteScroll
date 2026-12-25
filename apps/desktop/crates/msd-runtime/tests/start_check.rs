//! The start check inside `start_models` (plan 7.7): a runtime whose `--version` fails starts no
//! server, publishes nothing, and the status carries the message kind the UI translates. Its own
//! test binary, because the runtime and the model registry are process-wide.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use msd_components::extract::{InstallMarker, MARKER};
use msd_components::manifest::Manifest;
use msd_components::verify::sha256_hex;
use msd_types::backend::models;

fn fake_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_msd-fake-llama-server"))
}

const RUNTIME_BYTES: &[u8] = b"fake runtime archive";
const EMBED_BYTES: &[u8] = b"GGUF fake embedding model";

fn manifest() -> Manifest {
    let text = format!(
        r#"
schema = 1

[[component]]
id = "runtime"
role = "runtime"
name = "Answer engine"
version = "fake"
file = "fake-runtime.zip"
kind = "zip"
install_dir = "runtime/fake"
size = {rl}
sha256 = "{rs}"
license = "MIT"
urls = ["http://127.0.0.1:9/fake-runtime.zip"]
executable = "llama-server.exe"

[[component]]
id = "embed"
role = "embed"
name = "Meaning search"
version = "fake"
file = "fake-embed.gguf"
kind = "model"
size = {el}
sha256 = "{es}"
license = "Apache-2.0"
urls = ["http://127.0.0.1:9/fake-embed.gguf"]
dim = 8
pooling = "mean"
"#,
        rl = RUNTIME_BYTES.len(),
        rs = sha256_hex(RUNTIME_BYTES),
        el = EMBED_BYTES.len(),
        es = sha256_hex(EMBED_BYTES),
    );
    Manifest::parse_with(&text, true).unwrap()
}

fn root_with(name: &str, version: &str) -> PathBuf {
    let root =
        msd_components::scratch_dir().join(format!("start-check-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let components = root.join("components");
    let install = components.join("runtime").join("fake");
    std::fs::create_dir_all(&install).unwrap();
    std::fs::copy(fake_exe(), install.join("llama-server.exe")).unwrap();
    std::fs::write(install.join("fake-version"), version).unwrap();
    let marker = InstallMarker {
        id: "runtime".into(),
        version: "fake".into(),
        sha256: sha256_hex(RUNTIME_BYTES),
        files: 1,
    };
    std::fs::write(
        install.join(MARKER),
        serde_json::to_string(&marker).unwrap(),
    )
    .unwrap();
    let models_dir = components.join("models");
    std::fs::create_dir_all(&models_dir).unwrap();
    std::fs::write(models_dir.join("fake-embed.gguf"), EMBED_BYTES).unwrap();
    std::fs::write(
        models_dir.join("fake-embed.gguf.sha256"),
        sha256_hex(EMBED_BYTES),
    )
    .unwrap();
    root
}

fn wait_for_kind(kind: &str) -> msd_types::api::RuntimeStatus {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = msd_runtime::status();
        if status.message_kind.as_deref() == Some(kind) {
            return status;
        }
        assert!(Instant::now() < deadline, "no {kind}: {status:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn start(root: &Path) {
    msd_runtime::start_models_with(root, &root.join("components"), manifest()).unwrap();
}

#[test]
fn a_failing_start_check_starts_nothing_and_says_why() {
    // 0xC0000135: a DLL the loader could not find.
    let root = start_root("dll", "exit:-1073741515");
    start(&root);
    let status = wait_for_kind("missing_dll");
    assert!(status.message.unwrap().contains("Visual C++"));
    assert!(models().embedder().is_none());
    assert!(msd_runtime::running_pids().is_empty());
    let log = std::fs::read_to_string(root.join("logs").join("runtime.log")).unwrap();
    assert!(log.contains("start check of"), "{log}");
    msd_runtime::shutdown();

    // 0xC0000022: access denied (antivirus, Controlled Folder Access, a policy).
    let root = start_root("denied", "exit:-1073741790");
    start(&root);
    wait_for_kind("blocked");
    assert!(models().embedder().is_none());
    msd_runtime::shutdown();

    // A runtime that passes starts the embedding server as before.
    let root = start_root("ok", "");
    start(&root);
    let deadline = Instant::now() + Duration::from_secs(60);
    while models().embedder().is_none() {
        assert!(
            Instant::now() < deadline,
            "not published: {:?}",
            msd_runtime::status()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(msd_runtime::status().embed, "ready");
    msd_runtime::shutdown();
}

fn start_root(name: &str, version: &str) -> PathBuf {
    root_with(name, version)
}
