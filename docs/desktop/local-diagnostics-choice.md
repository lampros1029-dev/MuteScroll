# MuteScroll Desktop: local diagnostics choice (D20 override)

Recorded: 19 December 2026  
Scope: design only. No desktop product code in this step.  
Sources: `docs/desktop/ULTRAPLAN.md` sections 6.8, 7.7, 7.8, 8.4, 8.6 and decision D20; `docs/desktop/decisions.md` conflict C2; GitHub and GitLab API reads on 19 December 2026.  
Web product rule (unchanged): AGENTS.md says do not create a Sentry account; `SENTRY_DSN` stays unset. Desktop must not add a Sentry DSN either.

## Decision

MuteScroll Desktop keeps crash and health data on the PC. The user opens it from Help. Nothing uploads. Nothing opens a mail client. The operator sees a diagnostics file only when the user copies that file themselves.

**Recommended v1 stack (local Sentry alternative):**

| Role | Repo | Why it wins |
|---|---|---|
| Structured logs | [tokio-rs/tracing](https://github.com/tokio-rs/tracing) + `tracing-appender` (same repo) | Already the ultraplan 7.8 logger. MIT. Maintained. Writes rotating files on disk. |
| WebView log bridge | [tauri-apps/plugins-workspace](https://github.com/tauri-apps/plugins-workspace) `tauri-plugin-log` | Official Tauri 2 plugin. Windows supported. Apache-2.0 / MIT. Forwards frontend logs into the same local files. |
| Rust panics | Plan panic hook in `msd-diag` (optional helper: [rust-cli/human-panic](https://github.com/rust-cli/human-panic)) | Writes `logs\crash-<ts>.txt` with version and backtrace. No network. |
| Native crashes (v1 stretch, default on if dump flags stay small) | [EmbarkStudios/crash-handling](https://github.com/EmbarkStudios/crash-handling) (`crash-handler`, `minidumper`) + [rust-minidump/minidump-writer](https://github.com/rust-minidump/minidump-writer) | Local `.dmp` next to the crash text. Out-of-process writer. No upload. |
| User surface | Help: Create diagnostics file, preview, Open diagnostics folder, Copy path | Matches C2: data stays on the PC unless the user copies a local file. |

Do **not** ship `sentry`, `sentry-rust`, `sentry-native`, `tauri-plugin-sentry`, GlitchTip, Highlight, Bugsink, or self-hosted Sentry. Those products exist to send events to a server.

## Constraint that every candidate had to meet

1. Offline-first. No cloud account. No DSN.
2. Tauri 2 + Rust on Windows.
3. Crash and health data stay on the PC unless the user explicitly copies a local file.
4. No automatic upload.
5. No `mailto:` diagnostics flow.
6. No transcript text, questions, answers, or tokens in logs (ultraplan 7.8).
7. Licence allowlist from ultraplan 8.4: MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0, Unicode, public domain. GPL, AGPL, and NC stay out. FSL and PolyForm Shield also stay out of the shipping binary.

A “Sentry alternative” here means a local crash and health store the user can open. It does not mean a second error-tracking SaaS, and it does not mean hosting Sentry on Railway.

## Ranked repos

Stars, licence, and last activity were read from the GitHub or GitLab API on 19 December 2026. `pushed_at` is the last push. Rank is fit for this product, not star count.

| Rank | Repo | Stars | Licence | Last activity | Windows / Tauri fit | Verdict |
|---|---|---|---|---|---|---|
| 1 | [tokio-rs/tracing](https://github.com/tokio-rs/tracing) (`tracing-appender` lives in this repo) | 7103 | MIT | pushed 2026-12-18 | Native Rust. Daily rolling files. No Tauri coupling required. | **Adopt.** This is the local log store. |
| 2 | [tauri-apps/plugins-workspace](https://github.com/tauri-apps/plugins-workspace) (`tauri-plugin-log`) | 1867 (workspace); log mirror [tauri-plugin-log](https://github.com/tauri-apps/tauri-plugin-log) 118 | Apache-2.0 / MIT | workspace pushed 2026-12-19; log plugin 2026-12-15 | Official Tauri 2 plugin. README lists Windows. Rust ≥ 1.94. | **Adopt** as the WebView-to-file bridge, with the same redaction rules as 7.8. |
| 3 | Plan panic hook + [rust-cli/human-panic](https://github.com/rust-cli/human-panic) | human-panic 1855 | Apache-2.0 | human-panic last commit 2026-12-17 | Panic hook only. Writes a local report file. Default message asks the user to email the report. | **Keep the plan hook.** Use human-panic only if the email sentence is replaced with “the report is in Help → diagnostics”. |
| 4 | [EmbarkStudios/crash-handling](https://github.com/EmbarkStudios/crash-handling) | 196 | Apache-2.0 (also MIT licence files in tree) | pushed 2026-09-25 | `crash-handler` + `minidumper` IPC. Windows is a supported crash-handler target in the crate docs. | **Adopt for native crashes** if Phase 3 can keep dumps small (see privacy). Last push is older than the log crates; pin a tag and re-check at implementation. |
| 5 | [rust-minidump/minidump-writer](https://github.com/rust-minidump/minidump-writer) | 90 | MIT | pushed 2026-12-17 | Rust Breakpad writer. README: writing from inside the crashing process is unreliable; pair with an external monitor (`minidumper`). | **Adopt with rank 4.** Do not call it from the dying process as the only path. |
| 6 | [rust-minidump/rust-minidump](https://github.com/rust-minidump/rust-minidump) | 518 | MIT | pushed 2026-12-04 | Parses `.dmp` files. Useful for `read-diag` later. | Optional operator tool. Not required in the app. |
| 7 | [getsentry/sentry-rust](https://github.com/getsentry/sentry-rust) | 759 | MIT | last commit 2026-12-17; pushed 2026-12-17 | Official Rust SDK. Transports listed in the crate README are HTTP (`reqwest`, `curl`, `ureq`). `ClientOptions.dsn` is `Option<Dsn>`. Workspace includes `sentry-minidump` and `sentry-panic`. | **Reject for shipping.** Built to send events to a Sentry DSN. A missing DSN turns the client off; it does not become a local Help store. Custom in-memory transport would still pull Sentry types into a product that must not carry a DSN. |
| 8 | [getsentry/sentry-tauri](https://github.com/getsentry/sentry-tauri) (`tauri-plugin-sentry`) | 235 | MIT OR Apache-2.0 (`Cargo.toml`) | pushed 2026-12-15 | Best Tauri fit among Sentry crates. README: minidump feature on by default; forwards browser events through the Rust backend. Depends on `sentry` 0.49. | **Reject.** Same DSN upload path, plus WebView breadcrumbs that can pick up UI text. |
| 9 | [getsentry/sentry-native](https://github.com/getsentry/sentry-native) | 588 | MIT | pushed 2026-12-18 | Windows x64. Crashpad is the default desktop backend. Offline cache writes envelopes and `.dmp` files **until upload**. `sentry_options_set_dsn` is required API. | **Reject.** Offline mode is a retry queue for a server, not a local-only store. |
| 10 | [chromium/crashpad](https://github.com/chromium/crashpad) | 621 | Apache-2.0 | pushed 2026-12-18 | Mature Windows out-of-process crash dumps. C++ handler process. Chromium uses it to feed a reporter. | **Do not embed in v1.** Heavy next to a Tauri app. Rank 4–5 already write local minidumps in Rust. Revisit only if rank 4 fails a Windows crash test. |
| 11 | [getsentry/crashpad](https://github.com/getsentry/crashpad) | 29 | Apache-2.0 | pushed 2026-12-04 | Sentry fork, consumed by sentry-native. | **Reject.** Tied to the Sentry native SDK. |
| 12 | [GlitchTip backend](https://gitlab.com/glitchtip/glitchtip-backend) (canonical; GitHub [GlitchTip/GlitchTip](https://github.com/GlitchTip/GlitchTip) is a 2022 readme stub, 3 stars) | GitLab backend 372; meta repo 171; GitHub mirror [burke-software/GlitchTip](https://github.com/burke-software/GlitchTip) 216 | MIT | backend last activity 2026-12-19 | Self-hosted Sentry-protocol server (Postgres). Desktop still needs a DSN and an upload. | **Reject.** Needs a server the operator would run. Desktop would upload. |
| 13 | [bugsink/bugsink](https://github.com/bugsink/bugsink) | 2261 | PolyForm Shield 1.0.0 | pushed 2026-12-15 | Self-hosted error tracker. Still a server + client upload. | **Reject.** Server product, and the licence is outside the 8.4 allowlist. |
| 14 | [highlight/highlight](https://github.com/highlight/highlight) | 9398 | Apache-2.0 outside `enterprise/` and `highlight.io/` | pushed 2026-12-10 | Full-stack monitoring, session replay, logging. | **Reject.** Session replay would record transcript UI. Needs a backend. |
| 15 | [getsentry/self-hosted](https://github.com/getsentry/self-hosted) | 9670 | FSL-1.1-Apache-2.0 | pushed 2026-12-18 | Docker Compose. Official docs: 4 CPU cores, **16 GB RAM + 16 GB swap**, 20 GB disk; 32 GB RAM recommended. README: “low-volume deployments and proofs-of-concept”. | **Reject. Too heavy.** Also needs a DSN and an upload from every PC. FSL is outside the allowlist. |
| 16 | [getsentry/sentry](https://github.com/getsentry/sentry) | 46007 | FSL-1.1-Apache-2.0 | pushed 2026-12-19 | The SaaS/server itself. | **Reject.** Same as self-hosted, plus AGENTS.md forbids a Sentry account for the web product. |

GitHub search for `tauri crash reporter` and `tauri plugin crash` returned no maintained local-only crash plugin. The only maintained Tauri crash plugin found is `getsentry/sentry-tauri`, which uploads.

### Why sentry-rust “offline” modes do not qualify

- **sentry-rust** documents HTTP transports. Envelope cache, when present, exists so events can be sent later.
- **sentry-native** documents offline caching, retry/backoff, and storing minidumps as `.dmp` files in that cache for debugger access ([changelog #1607](https://github.com/getsentry/sentry-native/pull/1607)). The cache is still a queue in front of a DSN.
- **sentry-tauri** exists to merge WebView and Rust events and ship them through the Sentry Rust SDK.

A local file that happens to use the Sentry envelope format is still the wrong product: Help would show Sentry payloads, notices would list Sentry, and a later one-line DSN would start uploading. Desktop stays off that path.

### Why mail diagnostics are dropped

Ultraplan 7.8 already admitted the hole: a `mailto:` link cannot attach files, so the plan opened the mail client **and** Explorer with the zip selected, plus the sentence “Attach this file to the email”.

C2 / D20 override that flow:

- Opening mail is an invitation to send crash and health data off the PC.
- A zip can still hold GPU events, paths after redaction mistakes, and crash dumps. The safe default is that the file never leaves unless the user copies it.
- Mail is a poor support channel for a binary zip, and it puts diagnostics in the operator inbox by product design.
- The web privacy page and the desktop privacy section must stay aligned with “no telemetry”. Mail-on-click is still a send path.

Support still works: Help shows the folder, the user copies the zip if they want a human to look, and the operator reads it with `read-diag.ps1`. The app never starts that copy.

## Recommended v1 design

Data root stays the ultraplan layout under `%LOCALAPPDATA%\MuteScrollDesktop\` (exact folder names as in ultraplan section 2). Diagnostics live next to the existing logs.

```
logs\app-YYYYMMDD.log
logs\mcp-YYYYMMDD.log
logs\crash-<ts>.txt
logs\crash-<ts>.dmp          (native crash, small dump; omitted if the minidump lane slips)
state\health.json, hw.json, bench.json, crashcount
exports\diagnostics-<ts>.zip (created only when the user asks)
```

### Capture (always local)

1. **tracing + tracing-appender**, daily rotation, ≤ 7 files or 50 MB total (ultraplan 7.8). INFO never contains transcript text, questions, answers, tokens, or paths with the user name (`%USERPROFILE%` → `~`).
2. **tauri-plugin-log** forwards WebView logs into the same files. Frontend log calls go through the same redaction filter. Do not log reader contents, search queries, or chat text.
3. **Panic hook** writes `logs\crash-<ts>.txt`: app version, commit, panic message, backtrace. No transcript text.
4. **Native crash (Phase 3, same `msd-diag` crate):** start a small monitor (`minidumper` server) with the app. On a native crash, write `logs\crash-<ts>.dmp` with a **small** dump (threads, modules, exception context). Do **not** write a full-memory dump: process memory holds transcript text. If the minidump lane misses the Phase 3 gate, ship panic text + logs only; do not block v1 on Crashpad.
5. **Self-test and crash counter** stay as ultraplan 7.7: `state\health.json`, safe mode after 2 failed starts in the last 3. `install_id` stays local and is never sent.
6. Child `llama-server` crashes stay supervisor events (ultraplan 4.3 / 7.7). Record exit code and “runtime restarted” in the app log. Do not attach model prompts.

### Help surface (replaces mailto)

Help and repair, and Settings → Privacy:

| Control | What it does |
|---|---|
| Create diagnostics file | Builds the same zip as ultraplan 7.8 (version, Windows build, CPU/RAM/GPU, bench, component hashes, free disk, assistant entry status, Connections log **counts**, last 3 logs, crash files). Shows a preview. Writes the zip under the data root `exports\` folder. |
| Open diagnostics folder | Opens Explorer on `logs\` (and the zip if one was just created). |
| Copy path | Copies the zip path so the user can paste it into a folder or a message **they** start. |
| Open logs folder | Already in 6.8 Privacy. Keep it. |

No `mailto:`. No “Attach this file to the email”. No automatic upload. No Sentry DSN in `.env`, Railway, or the desktop binary.

Debug logging stays as 7.8: a switch that turns itself off after 24 h and says so.

### What the zip may contain

Keep the 7.8 field list. Add `crash-*.dmp` only when the dump is the small type above. Preview lists every file name and size before the zip is written. A redaction test fails CI if a fixture transcript sentence, a question, or a `%USERPROFILE%` path appears in INFO logs or in the zip listing contents that 7.8 already forbids.

### What this is not

- Not a phone-home health ping (D20 option “opt-in health ping” stays off).
- Not Windows Error Reporting upload. Ultraplan already suppresses WER dialogs for children via the Job Object; keep dumps in our folder.
- Not a change to hosted MCP tools, `chatgpt-plugin/`, or the web `SENTRY_DSN`.

## Changes versus ultraplan 7.8 mailto flow

Implementers treat this file as the D20 override. Ultraplan text stays historical until a later plan edit.

| Ultraplan today | v1 after this choice |
|---|---|
| 7.8: Create diagnostics file, preview, then `mailto:mutescroll.xyz@gmail.com?subject=MuteScroll Desktop <version> diagnostics` | Create diagnostics file, preview, write zip locally. No mailto. |
| 7.8: `explorer.exe /select,<zip>` plus “Attach this file to the email” | Open diagnostics folder / Copy path. Copy says the file stays on this PC. |
| 7.8: “Nothing uploads automatically; no Sentry.” | Keep. Add: no mail client, no DSN, Help is the only diagnostics UI. |
| 6.8 Help: “Create diagnostics file” | Same button, plus Open diagnostics folder and Copy path. |
| 6.8 Privacy: “Open logs folder. No telemetry.” | Keep. Add one line: crash and health files stay on this PC. |
| 8.2 `/desktop/beta`: “how to send diagnostics” | “how to open the diagnostics folder and copy the file if you choose to share it”. |
| 8.4 `/privacy`: “diagnostics only when the user sends them by email” | “diagnostics stay on the PC; MuteScroll does not receive them unless you copy a file and send it yourself”. Counsel sees this in D30. |
| 8.6 `/desktop` FAQ “does anything get uploaded” | Answer stays no telemetry; diagnostics stay local. |
| 8.6 `support-runbook.md` keyed on diagnostics fields | Keep the field list. Change intake: user copies a zip; the app does not email it. |
| 8.6 `read-diag.ps1` | Keep. Point it at a zip the operator already has. |
| D20 table: “None; diagnostics zip by email; no Sentry” | “None; local diagnostics store; Help opens the folder; no mail; no Sentry”. |
| Phase 3 L3d: “diagnostics zip with preview” | Same, plus folder/path actions. Drop mail. |
| Phase 10 beta: “every diagnostics zip triaged” | Triage only zips a tester chose to copy. No inbox collection from the app. |
| 7.7 panic hook `crash-<ts>.txt` | Keep. Add small local `.dmp` when the minidump lane lands. |
| Notices / `cargo about` | tracing, tracing-appender, tauri-plugin-log, and (if shipped) crash-handler, minidumper, minidump-writer. No Sentry crates. |

Error-state buttons that already say “Create diagnostics file” (ultraplan 6.9) stay. They open the local preview, not mail.

## Phase 3 implementation notes (when coding starts)

Lane L3d (`crates/msd-diag`) owns this. Suggested order:

1. tracing files + redaction tests (already planned).
2. Panic hook crash text (already planned).
3. Zip + preview (already planned). Replace mailto with Open folder and Copy path.
4. tauri-plugin-log into the same subscriber.
5. Optional: minidumper monitor + small dump. Gate on a Windows crash test that the `.dmp` does not contain a planted transcript sentence.

Do not add a network client to `msd-diag`. Do not read `SENTRY_DSN`.

## Evidence notes

- Self-hosted Sentry minimums: [develop.sentry.dev/self-hosted](https://develop.sentry.dev/self-hosted/) “Required Minimum System Resources”, read 19 December 2026: Docker 19.03.6, Compose 2.32.2, 4 CPU cores, 16 GB RAM + 16 GB swap, 20 GB disk; 32 GB RAM recommended.
- GlitchTip canonical hosting is GitLab (`gitlab.com/glitchtip/glitchtip-backend`, MIT). The GitHub org repo is a stale readme.
- `human-panic` README default text tells the user to email the report file. That sentence is incompatible with C2 unless rewritten.
- `minidump-writer` README: dumps of a crashing process should be written by another process.
- No spike was built. Repo metadata and READMEs were enough to choose the local stack.

## Out of scope

This document does not change `/privacy`, ultraplan, or AGENTS.md. Those edits wait for the legal phase and an operator YES where the plan already requires one. Web `SENTRY_DSN` stays unset.
