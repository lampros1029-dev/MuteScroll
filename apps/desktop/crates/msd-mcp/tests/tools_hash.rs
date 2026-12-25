//! Pins the desktop `tools/list` (ULTRAPLAN §5.4). This is the desktop server's own hash; the
//! hosted `apps/api-mcp/test/e2e/mcp-tools.test.ts` hash is separate and unaffected.
//! Changing a tool definition changes this hash and needs the operator's decision.

use msd_mcp::{tools_hash, tools_list, TOOL_NAMES};

const PINNED_TOOLS_SHA256: &str =
    "3be7ac20e6c544a752097c7da2e919ecd6574b81a642e9d28f1de053bca985c1";

#[test]
fn desktop_tools_list_hash_is_pinned() {
    let hash = tools_hash();
    assert_eq!(
        hash, PINNED_TOOLS_SHA256,
        "The desktop tools/list changed. If the operator approved the change, pin the new hash."
    );
}

#[test]
fn tools_list_is_deterministic() {
    assert_eq!(tools_hash(), tools_hash());
    assert_eq!(tools_list().as_array().unwrap().len(), TOOL_NAMES.len());
}

#[test]
fn claude_desktop_bundle_lists_the_same_tools() {
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../../../mcpb/manifest.json")).unwrap();
    let names: Vec<&str> = manifest["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, TOOL_NAMES);
    assert_eq!(manifest["name"], msd_mcp::SERVER_KEY);
    assert_eq!(manifest["display_name"], msd_mcp::SERVER_TITLE);
}
