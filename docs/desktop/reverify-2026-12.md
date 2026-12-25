# MuteScroll Desktop: Appendix A re-verify

Date: 2026-12-19
Scope: Phase 0 todo 5 (Appendix A) and todo 6 (read-only PC checks). Nothing was installed, bought, committed or deployed.
Plan: `docs/desktop/ULTRAPLAN.md` (facts last checked 2026-12-18).

Each row records the current value, the source URL, and whether the plan must change before Phase 1.

## Contradictions that should amend the plan

1. **llama.cpp pin and the Appendix A check command.** `GET /repos/ggml-org/llama.cpp/releases/latest` now returns the stable tag `v1.2.0` (published 2026-12-16), not a `bNNNNN` build. Nightly builds continue as GitHub pre-releases; the newest on this date is `b13521`. Plan-time `b13465` still exists (pre-release, 2026-12-18). Phase 1 must pick either `v1.2.0` or a named `b` tag, and Appendix A row 7 must stop treating `releases/latest` as a `b` tag.
2. **Rust MSRV if the dialog plugin is taken at current 2.x.** `tauri` 2.13.1 still requires rustc 1.92. `tauri-plugin-dialog` 2.9.0 requires rustc 1.94. Dialog 2.8.4 still requires 1.90. Pin dialog at 2.8.4, or raise the desktop MSRV to 1.94 and update `rust-toolchain.toml`.
3. **winget id for VS 2026 Build Tools.** The live package is `Microsoft.VisualStudio.BuildTools` version 18.13.2 (moniker `vs18-buildtools`). `Microsoft.VisualStudio.2026.BuildTools` is not in the winget source. Phase 1 todo 2 must use the live id. Workload and SDK component ids were not re-checked here.
4. **windows-2025 runner image.** Image `20261213.363.1` still lists Visual Studio Enterprise 2022 17.14. The runner-images notice says Visual Studio 2027 is available and Visual Studio 2026 labels begin deprecation in December. Local Phase 1 still wants VS 2026 Build Tools; CI should record the compiler that `windows-2025` actually provides.
5. **NSIS plugin signing (Appendix A row 29).** tauri-bundler source for tag `tauri-v2.13.1` copies NSIS plugin DLLs for signing (`copy_nsis_plugins_for_signing`) and calls `try_sign` on them. Built-in names include `System.dll` and `nsDialogs.dll`. The default `installer.nsi` contains `!uninstfinalize '${UNINSTALLERSIGNCOMMAND}'`. Phase 9 should confirm this on a signed test build before adding a separate `-NsisPlugins` pass.
6. **ChatGPT custom MCP plan coverage is still open.** OpenAI Help (updated about 3 days before this check) says custom MCP connections and full MCP support are for ChatGPT Business and Enterprise/Edu on the web. The same article and the developer docs still describe Plugins → Add custom MCP server, with no Developer Mode. The operator ChatGPT account screen was not opened in this pass. D12 and any copy that relies on either statement stay blocked until that screen is checked.
7. **rmcp advisories after RUSTSEC-2026-0189.** RustSec also lists RUSTSEC-2026-0457 (patched ≥ 3.7.0), RUSTSEC-2026-0461 (patched ≥ 3.6.0) and RUSTSEC-2026-0462 (patched ≥ 3.9.0). rmcp 3.16.0 is past all four. Track the package advisory list, not only 0189.
8. **MCP Inspector Node engines.** `@modelcontextprotocol/inspector` 2.20.0 requires Node `^22.23.4 || ^24.22.1 || >=26.12.1`. This PC has Node 26.4.0, which is outside those ranges. Phase 6 CI needs a matching Inspector pin or a Node that the current Inspector accepts.

Values that moved but do not force a product change: Tauri 3.0.0-alpha.7 is on crates.io (MSRV 1.95); stay on 2.13.1. C: free space is 41.81 GB (plan text said ≈ 44 GB). GitHub `releases/latest` for llama.cpp is no longer a `b` tag (item 1).

## Phase 0 todo 6: PC checks (read-only)

| Check | Result | Source |
|---|---|---|
| VBS | `VirtualizationBasedSecurityStatus = 2` (enabled and running). Non-admin `Get-CimInstance -Namespace root\Microsoft\Windows\DeviceGuard -ClassName Win32_DeviceGuard` succeeded. | plan 9.2 command |
| Memory Integrity (HVCI) | `SecurityServicesConfigured = {0}`, `SecurityServicesRunning = {0}`. HVCI is not running. Registry key `HKLM\...\HypervisorEnforcedCodeIntegrity` returned no `Enabled` value in this session. | same CIM class; registry read |
| Device Guard registry | `EnableVirtualizationBasedSecurity = 1` | `HKLM:\SYSTEM\CurrentControlSet\Control\DeviceGuard` |
| Session | Medium Mandatory Level (not elevated) | `whoami /groups` |
| C: free | 41.81 GB free of 475.61 GB | `Get-CimInstance Win32_LogicalDisk` |
| D: free | 313.69 GB free of 931.39 GB | same |
| `rustc --version` | `rustc 1.90.0 (1159e78c4 2025-09-14)` | local |
| `cargo --version` | `cargo 1.90.0 (840b83a10 2025-07-30)` | local |
| `where.exe link` | `C:\Program Files\Git\usr\bin\link.exe` only. MSVC `link.exe` is absent. | local |
| VS / vswhere | `vswhere.exe` not found under `Program Files (x86)\Microsoft Visual Studio\Installer`. `cl`, `cmake`, `ninja` not on PATH. | local |
| Node | v26.4.0; npm 11.6.2 | local |
| WebView2 Runtime | 159.0.4402.55 | HKLM EdgeUpdate client key |
| Windows | ProductName `Windows 10 Home`, DisplayVersion `26H2`, CurrentBuild `26300`, UBR `10248`, EditionID `Core`. Build 26300 is the Windows 11 26H2 line; ProductName still says Windows 10. | `HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion` |

VBS is on, so VirtualBox will use the Windows Hypervisor Platform and run slowly (plan 9.2). Leave VBS as it is unless the operator says otherwise.

## Appendix A rows

### 1. Tauri
- Plan: 2.13.1, tauri-bundler 2.11.x, MSRV 1.92; issue #15134 open.
- Current: stable `tauri` 2.13.1 (created 2026-12-12), rust_version 1.92, not yanked. Latest 2.x bundler is 2.11.1 (rust_version 1.92). crates.io `max_version` for `tauri` is 3.0.0-alpha.7 (rust_version 1.95, 2026-12-13). npm `@tauri-apps/cli` latest is 2.13.1. Issue #15134 is still open: "NSIS installer doesn't replace externalBin sidecar on reinstall".
- Sources: https://crates.io/api/v1/crates/tauri/2.13.1 ; https://crates.io/api/v1/crates/tauri ; https://crates.io/api/v1/crates/tauri-bundler ; https://registry.npmjs.org/@tauri-apps/cli/latest ; https://github.com/tauri-apps/tauri/issues/15134
- Amend: stay on 2.13.1. Do not take Tauri 3 alpha. Record bundler 2.11.1 as the current 2.11.x.

### 2. tauri-plugin-updater
- Plan: 2.14.1; raw JSON readable for `rollout_pct`.
- Current: 2.14.1 is the newest 2.x (rust_version 1.90). Source of `updater-v2.14.1` keeps `raw_json` on the update (`Update::raw_json`, `restore_update`).
- Sources: https://crates.io/api/v1/crates/tauri-plugin-updater ; https://raw.githubusercontent.com/tauri-apps/plugins-workspace/updater-v2.14.1/plugins/updater/src/updater.rs
- Amend: none.

### 3. Other Tauri plugins and tauri-specta
- Plan: versions compatible with Tauri 2.13.
- Current 2.x: single-instance 2.5.5; deep-link 2.6.3; dialog 2.9.0 (MSRV 1.94); notification 2.8.1; opener 2.7.3. tauri-specta newest is 2.0.0-rc.30 (2026-12-09).
- Sources: crates.io API for each crate name.
- Amend: dialog 2.9.0 raises MSRV (contradiction 2). Specta is still a release candidate; pin the rc that matches Tauri 2.13 at Phase 1.

### 4. rmcp
- Plan: 3.16.0, dual-era; RUSTSEC-2026-0189 and later.
- Current: 3.16.0 (2026-12-17), rust_version 1.88, Apache-2.0. GitHub release `rmcp-v3.16.0`. Advisories: 0189 patched ≥ 1.4.0; 0457 ≥ 3.7.0; 0461 ≥ 3.6.0; 0462 ≥ 3.9.0. 3.16.0 is past all of them. 0189 is HTTP Host-header DNS rebinding; stdio is unaffected. 0461 is Streamable HTTP server cache growth. 0462 is unbounded HTTP client bodies.
- Sources: https://crates.io/api/v1/crates/rmcp ; https://github.com/modelcontextprotocol/rust-sdk/releases/tag/rmcp-v3.16.0 ; https://rustsec.org/packages/rmcp.html
- Amend: list 0457, 0461 and 0462 next to 0189. Keep HTTP optional and loopback-only as planned.

### 5. rusqlite
- Plan: 0.44.0 bundled SQLite ≥ 3.43.0 with FTS5.
- Current: rusqlite 0.44.0 (2026-12-10), rust_version 1.89.0. Bundled `sqlite3.h` in tag v0.44.0 reports `SQLITE_VERSION` `"3.55.0"`. Startup assert `≥ 3.43.0` still holds. FTS5 compile option was not executed here (no install).
- Sources: https://crates.io/api/v1/crates/rusqlite ; https://raw.githubusercontent.com/rusqlite/rusqlite/v0.44.0/libsqlite3-sys/sqlite3/sqlite3.h
- Amend: none. Phase 1 still runs `pragma compile_options` and `select sqlite_version()`.

### 6. Text crates
- Plan: rust-stemmers Greek, else vendor Snowball 3; caseless; chardetng; simsimd licence.
- Current: rust-stemmers 1.2.0 includes `Algorithm::Greek` and `English`. caseless 0.2.2 MIT. chardetng 1.0.0 Apache-2.0 OR MIT. simsimd 6.5.16 Apache-2.0.
- Sources: https://docs.rs/rust-stemmers/latest/rust_stemmers/enum.Algorithm.html ; crates.io API
- Amend: none. Greek stemming can stay on rust-stemmers 1.2.0.

### 7. llama.cpp
- Plan: newest tag at Phase 1 (`b13465` at plan time); CMake options; server flags; default port 9931; issue #18571; Vulkan; Windows clang + LLVM OpenMP fallback.
- Current: stable release `v1.2.0` (2026-12-16). Newest pre-release `b13521` (2026-12-19). `b13465` still published. Issue #18571 is closed (2026-06-19). On `b13521`, ggml CMake still has `GGML_VULKAN`, `GGML_BACKEND_DL`, `GGML_CPU_ALL_VARIANTS`, `GGML_OPENMP` (default ON). Server README: `--port` default 9931; `--fit`, `--fit-target`, `--pooling`, `--embeddings`, `--rerank`, `--jinja`, `--reasoning-budget`, `--no-webui` still documented. Windows build docs still describe MSVC or clang, and clang + `GGML_OPENMP_FETCH` for LLVM OpenMP. Vulkan Shaderc note: v2026.4 or newer.
- Sources: https://api.github.com/repos/ggml-org/llama.cpp/releases/latest ; https://github.com/ggml-org/llama.cpp/releases/tag/b13521 ; https://github.com/ggml-org/llama.cpp/issues/18571 ; https://raw.githubusercontent.com/ggml-org/llama.cpp/b13521/ggml/CMakeLists.txt ; https://raw.githubusercontent.com/ggml-org/llama.cpp/b13521/tools/server/README.md ; https://raw.githubusercontent.com/ggml-org/llama.cpp/b13521/docs/build.md
- Amend: contradiction 1. Re-pick the pin in Phase 1. Keep `GGML_OPENMP=OFF` as planned.

### 8. Build environment
- Plan: VS 2026 Build Tools winget id `Microsoft.VisualStudio.2026.BuildTools`; windows-2025 runner; Vulkan SDK; Intel SDE.
- Current: winget package is `Microsoft.VisualStudio.BuildTools` 18.13.2. VS 2022 Build Tools remain as `Microsoft.VisualStudio.2022.BuildTools` 17.14.47. This PC has no VS install. windows-2025 image 20261213.363.1 lists VS Enterprise 2022 17.14; notice of VS 2027 and VS 2026 label deprecation. Vulkan SDK pin and Intel SDE licence were not re-fetched in this pass.
- Sources: `winget search` / `winget show` on this PC; https://raw.githubusercontent.com/actions/runner-images/main/images/windows/Windows2025-Readme.md
- Amend: contradictions 3 and 4. Re-check workload ids after the id change.

### 9. Models
All listed repos exist, are public, ungated, and not disabled. File sizes below are LFS bytes from the tree API at the repo HEAD commit on this date. Plan sizes in MB match these files when rounded as the plan did.

| Role | Repo | Commit | File | Bytes | Licence |
|---|---|---|---|---|---|
| Embeddings | ggml-org/embeddinggemma-2-GGUF | 6ea3e3a309d12a4779cfda98b8c19800d2d5da71 | embeddinggemma-2-Q8_0.gguf | 309855456 | apache-2.0 |
| Embeddings slow line | unsloth/embeddinggemma-2-GGUF | 031f0d4b35536f69ab3509d4893c923264fcf253 | embeddinggemma-2-UD-Q4_K_XL.gguf | 175673856 | apache-2.0 |
| Embeddings base | google/embeddinggemma-2 | f9972ac22e696a105c482202646979e33e4b5a1e | (safetensors repo) | — | apache-2.0 |
| Starter | unsloth/Qwen3.5-2B-GGUF | f6d5376be1edb4d416d56da11e5397a961aca8ae | Qwen3.5-2B-Q4_K_M.gguf | 1280835840 | apache-2.0 |
| T3 | unsloth/Qwen3.5-4B-GGUF | e87f176479d0855a907a41277aca2f8ee7a09523 | Qwen3.5-4B-Q4_K_M.gguf | 2740937888 | apache-2.0 |
| CI | unsloth/Qwen3.5-0.8B-GGUF | 6ab461498e2023f6e3c1baea90a8f0fe38ab64d0 | Qwen3.5-0.8B-Q4_K_M.gguf | 532517120 | apache-2.0 |
| T2 | unsloth/gemma-4-E2B-it-GGUF | 0314792d7f1f7e229411f620751375812bb9faf2 | gemma-4-E2B-it-Q4_K_M.gguf | 3106738272 | apache-2.0 |
| Best quality | unsloth/gemma-4-E4B-it-GGUF | bfc15c382204943c3a8fff0c750b94ae2364d7a3 | gemma-4-E4B-it-Q4_K_M.gguf | 4977171584 | apache-2.0 |
| bge-m3 | gpustack/bge-m3-GGUF | 2d48f1737679ad900d5c26c5aad5410e9c70fdca | bge-m3-Q8_0.gguf | 634553760 | mit |
| reranker | gpustack/bge-reranker-v2-m3-GGUF | 3093af03b1a635e67b084b1d8c03c5f5e020fd05 | Q8_0 635676416; Q4_K_M 438376864 | apache-2.0 |

EmbeddingGemma-2 card: Apache-2.0; mean pooling; prompts `SearchQuery` = `task: search result | query: {query}` and document `title: {title} | text: {content}`. Gemma 4 licence page is Apache License 2.0. Qwen3.5 cards point at Apache-2.0. FlashRank on PyPI is 0.2.10.

Sources: `https://huggingface.co/api/models/<repo>` and `/tree/<commit>`; https://huggingface.co/google/embeddinggemma-2 ; https://ai.google.dev/gemma/docs/gemma_4_license ; https://pypi.org/pypi/FlashRank/json

Amend: pin these commits in Phase 3 (plan already says Phase 3). No licence contradiction.

### 10. MCP spec
- Plan: 2026-07-28 current; `server/discover`, `_meta`, required headers, errors -32020 / -32022; legacy 2025-11-25 / 06-18 / 03-26.
- Current: versioning page says the current protocol version is 2026-07-28. Dual-era = modern 2026-07-28 plus legacy initialize handshake (2025-11-25 and earlier). `server/discover` is mandatory for servers. Unsupported version error code is -32022. Changelog: HeaderMismatch is -32020. Docs index still lists 2025-11-25, 2025-06-18 and 2025-03-26.
- Sources: https://modelcontextprotocol.io/specification/versioning.md ; https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning.md ; https://modelcontextprotocol.io/specification/2026-07-28/changelog.md ; https://modelcontextprotocol.io/llms.txt
- Amend: none.

### 11. MCP tooling
- Current npm: `@modelcontextprotocol/conformance` 0.2.0; `@modelcontextprotocol/inspector` 2.20.0 (engines `^22.23.4 || ^24.22.1 || >=26.12.1`). Node 26.4.0 on this PC is outside those ranges. `@anthropic-ai/mcpb` 2.1.2.
- Sources: https://registry.npmjs.org/@modelcontextprotocol/conformance/latest ; https://registry.npmjs.org/@modelcontextprotocol/inspector/latest ; https://registry.npmjs.org/@anthropic-ai/mcpb/latest
- Amend: pin an Inspector version that accepts Node 26.4.0, or raise Node before Phase 6. Confirm `.mcpb` manifest 0.3 in Phase 6.

### 12. Client configs
- Not fully re-walked in this pass (vendor docs for Claude, Codex, Cursor, VS Code, and the others). Monthly re-verify remains in Phase 12.
- Amend: none from this pass.

### 13. Online assistants / ChatGPT custom MCP
- Current: Help article "Connecting custom MCP servers in ChatGPT" says availability is Business and Enterprise/Edu on ChatGPT web. Connection steps: Plugins → plus → Add custom MCP server. Developer Mode is not required. Developer docs at platform.openai.com/docs/mcp give the same Plugins path. AGENTS.md matches that path. a3's Business/Enterprise-only note matches the Help availability paragraph. The operator account screen was not checked.
- Sources: https://help.openai.com/en/articles/12584461-developer-mode-apps-and-full-mcp-connectors-in-chatgpt-beta ; https://platform.openai.com/docs/mcp ; https://developers.openai.com/plugins/deploy/connect-chatgpt
- Amend: contradiction 6. Keep D12 blocked until the operator's ChatGPT screen is checked.

### 14. Astryx
- Current: `@astryxdesign/core`, `@astryxdesign/cli`, `@astryxdesign/theme-neutral` latest 0.7.29, MIT. CLI engines.node `>=22.13.0`. Package bin: `./clients/cli/bin/astryx.mjs`. Node on this PC is 26.4.0. `astryx doctor` was not run (would need a project install).
- Sources: https://registry.npmjs.org/@astryxdesign/core/latest ; `/cli/latest` ; `/theme-neutral/latest` ; https://registry.npmjs.org/@astryxdesign/cli/0.7.29
- Amend: none. Stay pinned at 0.7.29.

### 15. Signing
- SSL.com IV: $129.00/yr on the product page. IV is for a verified personal name, no business entity. eSigner works with GitHub Actions. Standard validation; express +$329. eSigner tiers on the signing-service checkout: Tier 1 $15.00/mo, Tier 2 $63.75/mo, Tier 3 $131.25/mo, Tier 4 $187.50/mo; extra credentials $20/mo; 30 days free on a new certificate. Signature counts per tier were not visible in the HTML scrape.
- Certum: Open Source Code Signing in the Cloud €49.00; Standard Code Signing in the Cloud €209.00; EV €379.00. Standard product text: certificate data may be natural person, natural person plus organisation, or organisation; SimplySign cloud.
- Azure Artifact Signing / Trusted Signing quickstart: Public Trust organisations in the listed countries including the European Union. "Individual developers must be located in the United States or Canada." Greece is not in that individual list.
- CA/B: subscriber certificate validity MUST NOT exceed 460 days.
- Sources: https://www.ssl.com/products/software-integrity/code-signing/iv/ ; https://www.ssl.com/products/software-integrity/signing-service/ ; https://shop.certum.eu/standard-code-signing-in-the-cloud.html ; https://shop.certum.eu/data-safety/code-signing-certificates.html ; https://learn.microsoft.com/en-us/azure/trusted-signing/quickstart ; https://cabforum.org/working-groups/code-signing/requirements/
- Amend: none for D5. Azure stays closed to this EU individual. Read eSigner signature counts from the SSL.com order screen before choosing a tier.

### 16. Windows
- Windows 10 Home and Pro: end of support 14 October 2025. 22H2 is the final Windows 10 version. ESU is a paid yearly programme after that date; devices must run 22H2. Consumer ESU page exists. Commercial ESU Year One starts November 2025; maximum three years.
- WebView2 / Edge: Microsoft Edge and WebView2 Runtime continue to receive updates on Windows 10 22H2 until at least October 2028. ESU is not required for those runtime updates. WebView2 supports Windows 10 SAC 1709 and later, including LTSC 2021.
- Sources: https://learn.microsoft.com/en-us/lifecycle/products/windows-10-home-and-pro ; https://learn.microsoft.com/en-us/windows/whats-new/extended-security-updates ; https://www.microsoft.com/en-us/windows/extended-security-updates ; https://learn.microsoft.com/en-us/deployedge/microsoft-edge-supported-operating-systems ; https://learn.microsoft.com/en-us/microsoft-edge/webview2/
- Amend: D14 label can stay. Requirements copy should keep "Windows 11 recommended" because Windows 10 is past end of support.

### 17. GitHub Releases
- About releases: up to 1000 assets per release; each file under 2 GiB; no limit on total release size or bandwidth. Data file `max_file_size` is `2 GiB`; `release_asset_limit` is `1000`.
- Acceptable Use §9: GitHub may throttle or limit significantly excessive use versus similar users.
- Immutable releases: published assets and tags cannot change; create as draft, attach assets, then publish. `gh release verify` and `gh release verify-asset` exist.
- Plan mirror parts ≤ 1.9 GiB fit under 2 GiB. A multi-GB model set as many release assets is within the published size rules. Residual AUP throttle risk remains if download volume is extreme.
- Sources: https://docs.github.com/en/repositories/releasing-projects-on-github/about-releases ; https://raw.githubusercontent.com/github/docs/main/data/variables/large_files.yml ; https://raw.githubusercontent.com/github/docs/main/data/variables/releases.yml ; https://docs.github.com/en/site-policy/acceptable-use-policies/github-acceptable-use-policies ; https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases ; https://docs.github.com/en/code-security/how-tos/secure-your-supply-chain/secure-your-dependencies/verify-release-integrity
- Amend: none. Keep byte-split parts and `--latest=false`. Re-read AUP before the first model upload.

### 18. Hugging Face
- Rate-limit docs (table dated September '25 on the page): anonymous per IP, 5-minute window, API 500, resolvers 3,000, pages 100. 429 on exceed. `resolve/<commit>` URLs are the resolver bucket. Tree API returns `lfs.oid` (confirmed on the model trees above).
- Source: https://huggingface.co/docs/hub/rate-limits.md
- Amend: none.

### 19. Cloudflare R2
- Only if D7c. Pricing page updated 2026-12-15: Standard storage list price shown as $0.0185 / GB-month on the current table, with a note that new subscriptions on or after 2027-01-01 pay $0.0185 and earlier subscriptions keep $0.015 until 2027-03-15. Class A $4.50 / million; Class B $0.36 / million; egress free.
- Source: https://developers.cloudflare.com/r2/pricing/index.md
- Amend: if D7c is ever used, use the live rate, not an older $0.015 figure.

### 20. EU AI Act
- Commission page: AI Act applicable 2 August 2026, with listed exceptions. Transparency rules in effect August 2026. AI Omnibus entered into force 27 July 2026 (OJ L 2026/1744). High-risk Annex III date moved to 2 December 2027. Art. 50 transparency (tell people they are interacting with a machine) remains the desktop label duty.
- Sources: https://digital-strategy.ec.europa.eu/en/policies/regulatory-framework-ai ; https://eur-lex.europa.eu/legal-content/EN/TXT/?uri=OJ:L_202601744
- Amend: counsel pack should cite the Omnibus text. No change to the planned AI labels from this pass.

### 21. MuteScroll production (repo only)
- `ACCOUNT_JOB_TTL_DAYS` default in `apps/api-mcp/src/config.ts` is 7. Production Railway value was not read (secrets sit nearby; operator reads it).
- Export formats in `apps/web/src/lib/api/types.ts`: `txt`, `md`, `srt`, `vtt`, `json`, `docx`.
- Both `formatTimestamp` copies exist: `packages/shared/src/credits.ts`, `apps/web/src/lib/format.ts`.
- `seek-url.ts` hosts: `youtu.be`, `youtube.com`, `m.youtube.com`, `music.youtube.com`, `vimeo.com`, `player.vimeo.com`. Do not widen.
- Next free migration number: 016 (`015_promo_codes.sql` is the latest file).
- Groq daily request limit: not re-read from production.
- Amend: none.

### 22. Node toolchain
- Node v26.4.0 present. Root `package.json` has Vite `^7.3.7` and Vitest `^5.0.4`. Astryx CLI needs Node ≥ 22.13.
- Amend: none. Inspector engines may still need a Node bump (row 11).

### 23. NSIS
- nsis.sourceforge.io download page: NSIS 3.13. tauri-bundler `tauri-v2.13.1` cache dir `NSIS-3.13`, URL `https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.13/nsis-3.13.zip`. 3.13 is ≥ 3.08 for `!uninstfinalize`.
- Sources: https://nsis.sourceforge.io/Download ; tauri-bundler `nsis/mod.rs` at tag tauri-v2.13.1
- Amend: none.

### 24. Greek in the Tauri NSIS bundler
- Default `installer.nsi` at tag tauri-v2.13.1 uses `!insertmacro MUI_LANGUAGE "{{this}}"`. Whether `"languages": ["Greek"]` ships Greek strings was not proven without a bundler run. `customLanguageFiles` remains the fallback.
- Source: https://raw.githubusercontent.com/tauri-apps/tauri/tauri-v2.13.1/crates/tauri-bundler/src/bundle/windows/nsis/installer.nsi
- Amend: none until a Phase 1/9 bundler listing.

### 25. WebView2 minimum
- This PC has WebView2 159.0.4402.55, above Chromium 125. Evergreen is the planned path. LTSC / managed-PC behaviour was not tested.
- Amend: none.

### 26. `mcpb sign` with a cloud key
- `@anthropic-ai/mcpb` 2.1.2 `signMcpbFile` reads a PEM certificate file and a PEM private key file from disk and builds PKCS#7. An eSigner cloud HSM key is not a local PEM. Plan assumption holds: `.mcpb` likely ships unsigned; the bridge inside stays Authenticode-signed.
- Source: https://raw.githubusercontent.com/anthropics/mcpb/main/src/node/sign.ts ; npm 2.1.2
- Amend: none. VM2 still tests what Claude Desktop shows for an unsigned bundle.

### 27. eSigner pricing
- Monthly tiers as in row 15. Per-signature counts were not extracted from the public HTML. Choose the tier from the release signature count after reading the order screen.
- Amend: fill signature counts before the operator buys.

### 28. GitHub Actions triggers
- Docs still describe `workflow_dispatch` and `schedule`. Plan rule stands: those events run from workflow files on the default branch. Not re-litigated beyond the events page fetch.
- Source: https://raw.githubusercontent.com/github/docs/main/content/actions/reference/workflows-and-actions/events-that-trigger-workflows.md
- Amend: none.

### 29. Signing NSIS extras
- See contradiction 5. Bundler source for 2.13.1 signs plugin copies when signing is enabled, and the template has `!uninstfinalize`. Confirm on a signed test build.
- Amend: if the signed test build shows Valid signatures on `$PLUGINSDIR` DLLs and on installed `uninstall.exe`, drop the extra `-NsisPlugins` step.

### 30. VirtualBox CPU profile
- VirtualBox is not installed. CPU profile and `--cpuexecutioncap` were not tested. VBS is running (todo 6).
- Amend: none until Phase 1 L1f.

## Open items (not contradictions)

- Operator ChatGPT account screen for custom MCP (row 13).
- Production `ACCOUNT_JOB_TTL_DAYS` and Groq daily limit (row 21).
- eSigner signatures per tier (row 27).
- Astryx `doctor`, templates, and CSP inline-style need (row 14) after the UI install.
- Client config paths (row 12).
- VS 2026 workload / Windows SDK component ids after the winget id fix (row 8).
- Greek NSIS strings (row 24) and signed NSIS extras (row 29) on a real bundle.
- VirtualBox CPU profile (row 30).

## Stop condition note

Phase 0 stop condition asks for `docs/desktop/reverify-2026-12.md` with no open contradiction. This file records open contradictions 1–7. The plan should be amended, or each contradiction explicitly accepted, before Phase 1.
