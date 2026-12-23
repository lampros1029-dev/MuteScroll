# Plan amendments from the 19 December 2026 re-verify

Source: `docs/desktop/reverify-2026-12.md`. These amend `docs/desktop/ULTRAPLAN.md` before Phase 1 continues. Nothing here authorizes an install, purchase, merge, or deploy.

1. **llama.cpp pin.** `releases/latest` is now stable `v1.2.0`, not a `b` tag. Phase 1 must pin either `v1.2.0` or a named nightly such as `b13521`. Plan-time `b13465` still exists. Appendix A row 7 must stop treating `releases/latest` as a `b` tag.
2. **Dialog plugin MSRV.** `tauri-plugin-dialog` 2.8.4 conflicts with Tauri 2.13.1 (`gtk-sys`). Keep dialog **2.9.0** and raise the desktop MSRV to **rustc 1.94**.
3. **VS Build Tools winget id.** Use `Microsoft.VisualStudio.BuildTools` (live version 18.13.2). `Microsoft.VisualStudio.2026.BuildTools` is not in the winget source.
4. **CI compiler.** `windows-2025` still ships Visual Studio 2022 17.14. Record the compiler CI actually uses. Local Phase 1 still wants the live VS Build Tools package.
5. **NSIS plugin signing.** tauri-bundler 2.13.1 already copies and signs NSIS plugin DLLs, and the template has `!uninstfinalize`. Confirm on a signed test build before adding a separate `-NsisPlugins` pass.
6. **ChatGPT custom MCP copy.** Help still says Business/Enterprise, while Plugins → Add custom MCP server is still documented. Do not write copy that depends on either statement until the operator account screen is checked.
7. **rmcp advisories.** Track RUSTSEC-2026-0189, 0457, 0461, and 0462. rmcp 3.16.0 is past all four.
8. **MCP Inspector Node.** Inspector 2.20.0 rejects this PC’s Node 26.4.0. Phase 6 CI needs a matching Inspector pin or a Node version the Inspector accepts.

## This PC, 19 December 2026

- rustc/cargo 1.90.0. Plan and `apps/desktop/rust-toolchain.toml` need 1.92.0.
- Only Git’s `link.exe` is on PATH. MSVC `link.exe`, `cl`, `cmake`, `ninja`, and `vswhere` are absent.
- Node v26.4.0. WebView2 159.0.4402.55.
- C: 41.81 GB free. D: 313.69 GB free.
- VBS is on. Memory Integrity is off. Leave VBS as it is (D33).
