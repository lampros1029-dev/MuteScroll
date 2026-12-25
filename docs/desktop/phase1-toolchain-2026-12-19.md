# MuteScroll Desktop Phase 1 toolchain

Date: 19 December 2026
Scope: D15 Rust 1.94 and VS Build Tools on this PC. VirtualBox, Windows ISOs, VBS, and Memory Integrity were left unchanged (D33). Nothing was committed, pushed, merged, or deployed. Hosted MCP tools were not touched.

## Installed

- `rustup toolchain install 1.94.0 --component clippy --component rustfmt --target x86_64-pc-windows-msvc`
- In `apps/desktop`, `rustc 1.94.0 (4a4ef493e 2026-03-02)`, `cargo 1.94.0`, `rustfmt 1.8.0-stable`, `clippy 0.1.94`
- `apps/desktop/rust-toolchain.toml` already pinned channel `1.94.0` with clippy and rustfmt. Left unchanged.
- `apps/desktop/Cargo.toml` still pins `tauri-plugin-dialog = "=2.9.0"`.
- rustup default remains `stable` at `rustc 1.90.0`. Desktop uses `rust-toolchain.toml`.

## Not installed

Visual Studio Build Tools did not install. Live winget id `Microsoft.VisualStudio.BuildTools` 18.13.2 was used, with VCTools and Windows 11 SDK 26100.

Two attempts, both from a Medium Mandatory Level session:

1. 19:38:44–19:40:49 Athens
2. 19:41:35–19:43:38 Athens

Each time winget downloaded and verified `vs_BuildTools.exe`, then the installer exited **1602**. Log `%TEMP%\dd_vs_BuildTools_decompression_log.txt`:

```
User may have declined UAC prompt
Error 0x80070642: Failed to start the process
```

`0x80070642` is 1602. During the second attempt, screen capture failed because a UAC elevation prompt was on the secure desktop. The exact UAC dialog text could not be read from this session. `vswhere.exe` is still absent. MSVC `link.exe` is still absent. PATH still resolves `link.exe` to `C:\Program Files\Git\usr\bin\link.exe`.

C: free space stayed above 10 GB (about 40.6 GB before, 39.7 GB after crate downloads). Disk space did not block the install.

## Checks

| Command | Result |
|---|---|
| `cargo check --workspace` in `apps/desktop` with `$env:CARGO_TARGET_DIR='C:\msd-target'` | Failed, exit 101. Git `link.exe` rejected MSVC args (`extra operand ...rcgu.o`). VS developer shell was not entered because Build Tools are not installed. |
| `npx @tauri-apps/cli@2.13.1 build --debug --no-bundle` | Not run. Cargo check did not pass. |
| `npm --prefix apps/desktop/ui run build` | Passed. Vite built `dist/` in 1.27s. |
| `npm --prefix apps/desktop/ui run astryx -- doctor` | 0 fails, 3 warns, 13 pass. Warns: Core stylesheets not imported, theme package not wired, `astryx` on PATH is not the Astryx CLI. |

## Remaining blocker

Approve the Visual Studio Build Tools UAC prompt on this PC, then rerun the same winget install. After that, Enter-VsDevShell, confirm `link.exe` is under `VC\Tools\MSVC`, and rerun `cargo check --workspace` and the Tauri debug build.
