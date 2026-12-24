# Desktop MCP conformance

Runs in `.github/workflows/desktop-mcp.yml` (windows-2025) and on a dev PC.

- `pipe-server/`: a test-only cargo package (its own workspace) that serves msd-mcp's
  `DesktopServer` over `FakeBackend::sample()` on a named pipe with every client allowed.
  `msd-test-pipe-server.exe \\.\pipe\<name>` prints `READY <name>` and stops when stdin closes.
- `conformance.mjs --bridge <mutescroll-desktop-mcp.exe> --server <msd-test-pipe-server.exe>`:
  raw JSON-RPC through the real bridge: initialize on 2025-03-26, 2025-06-18 and 2025-11-25,
  server name and title, tools/list against the pinned hash in
  `crates/msd-mcp/tests/tools_hash.rs` (serde-compatible canonical JSON), the tool names of
  `mcpb/manifest.json`, search and fetch with structured content, an unknown tool and a bad
  argument as errors, JSON-only stdout, an unsupported version answered with a supported one, 10
  concurrent bridges, and a server log without query text.
- `inspector.mjs`: the MCP Inspector CLI (`@modelcontextprotocol/inspector@2.20.0`, Node
  `^22.23.4 || ^24.22.1 || >=26.12.1`, amendment 8) through the bridge in the legacy and modern
  protocol eras: tools/list, search, fetch and an unknown tool. CI installs it into a temp prefix
  with `--engine-strict`; it is never installed on a dev PC (`--dry-run` prints the commands).

```powershell
. .\scripts\dev-env-xwin.ps1 -TargetDir D:\msd-targets\<you>
cargo build -p msd-bridge
cargo build --manifest-path tests/mcp-conformance/pipe-server/Cargo.toml
node tests/mcp-conformance/conformance.mjs --bridge D:\msd-targets\<you>\debug\mutescroll-desktop-mcp.exe `
  --server D:\msd-targets\<you>\debug\msd-test-pipe-server.exe
```

The pipe server's `Cargo.lock` is a copy of `apps/desktop/Cargo.lock` trimmed by cargo (same versions).
CI copies the main lock in before each build; on a PC do the same when a crate's dependencies change.
