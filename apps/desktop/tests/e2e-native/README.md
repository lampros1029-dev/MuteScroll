# Native end-to-end harness

Drives the real MuteScroll Desktop window (WebView2) over its debugging port with Playwright from
`apps/desktop/ui/node_modules`. It never touches a real profile: the app, the bridge and anything
they start run with a fake `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, `HOME`, `CLAUDE_CONFIG_DIR`,
`CODEX_HOME` and a throw-away `MSD_DATA_ROOT`, and the real assistant configs are hashed before
and after (read only). No path in these scripts is absolute.

## The suite

```powershell
# Dev PC, real models (one agent at a time on the GPU):
$env:MSD_E2E_REAL = "1"
$env:MSD_E2E_COMPONENTS = "D:\msd-dev-data\components"   # the pinned runtime and the real models
node tests/e2e-native/run.mjs --app <target>\debug\MuteScrollDesktop.exe --work D:\msd-tmp\e2e-run

# CI (windows-2025, .github/workflows/desktop-e2e.yml): the fake runtime
node tests/e2e-native/run.mjs --app <exe> --bridge <mutescroll-desktop-mcp.exe> `
  --runtime fake --fake-server <target>\debug\msd-fake-llama-server.exe --launcher <launcher.exe>

# No models (search-only; offline mode stays on)
node tests/e2e-native/run.mjs --app <exe> --runtime none
```

The app needs its embedded UI (`npx @tauri-apps/cli@2.13.1 build --debug --no-bundle`, or a
release build). `run.mjs` copies the exe (and the bridge next to it) into `<work>\app`, so the
build folder is never changed. Output goes to `MSD_E2E_OUT` (default `tests/e2e-native/out`,
gitignored): `report-<mode>.json`, screenshots in `shots\`, app logs in `logs\`.

Checks, in order: the window opens on `tauri.localhost` with the IPC; onboarding is completed and
English picked (a new profile follows the PC's display language); three exports of the msd-ingest
fixtures are imported (JSON, Markdown, SRT); Search finds a passage with its timestamp, a nonsense
query shows the no-match hint, a Greek query finds the Greek transcript; the ranking model orders a
search (real and fake); Ask streams and finishes
(real: answered with a source; fake: answered; none: the download and search offers); the Greek UI;
offline mode's banner and "Turn off offline mode"; an assistant through the real bridge
(initialize, the pinned tools hash, the approval question answered in the app's dialog, search,
fetch, JSON-only stdout); no console errors or CSP violations; `--quit-running` ends the app and
nothing of ours is left; the real assistant configs are unchanged.

## Wave-3 feature checks (`wave3.mjs`)

```powershell
# Dev PC, real models (take the GPU lock first). The core root's components folder is a junction
# to MSD_E2E_COMPONENTS; Repair works on hard links, never on that folder.
$env:MSD_E2E_OUT = "<run folder>"; $env:MSD_E2E_COMPONENTS = "<dev components folder>"
node tests/e2e-native/update-feed.mjs prepare --dir <run folder>\update-feed --port 47811
npx --prefix ui tauri build --debug --no-bundle                     # the app under test
npx --prefix ui tauri build --debug --no-bundle --config <run folder>\update-feed\tauri-test-config.json
#   (a second, test-only build with the throw-away updater key; copy each exe aside first)
node tests/e2e-native/wave3.mjs --app <exe> --updater-app <updater test exe> [--phase core,stopload,...]
```

Phases: `core` (onboarding through its buttons, Choose files in the native dialog, the
near-duplicate prompt with Merge and Keep both, search, a cited answer, Stop, a summary, import
errors in Greek, battery pause and resume, the Settings switches, an assistant through the bridge
with approval, backup and restore, diagnostics with and without crash files), `stopload` (Stop
while the answer model loads; the next question uses the same load), `integrity` (damaged copies
of corpus.sqlite and catalog.sqlite after an unclean exit, and a damaged catalog header after a
clean one), `net` (a metered connection holds downloads; a dead local proxy keeps anything from
reaching the internet), `repair` (Remove models on hard links; the outcome names roles), `move`
(Move data with a throw-away `HKCU\Software\MuteScroll\DesktopTest-*` key that the run deletes,
together with `Software\MuteScroll` when that was left empty; the moved folder must be private),
`webview2` (an old WebView2 version through the seam: start-test kind, banner, native dialog),
`updater` (a local signed feed: rollout 0 %, a bad signature, a signature for another version,
rollout 100 % ready, then a signed manifest that blocks this version, then Install now with the
feed's file that is not a program: the update stays ready, no handover marker is left, and the
assistant pipe still answers).

The probes come from the debug build's test seams: `MSD_TEST_SEAMS` names a JSON file the app
reads on every use (`src-tauri/src/testseam.rs`; release builds never read it). `update-feed.mjs`
makes its keys in memory, signs everything up front and keeps only the public halves (the temp
tauri config and `seams-manifest.json`). `tools/pick-files.ps1` fills the native file dialog
through UI Automation (`WM_SETTEXT` and `BM_CLICK`, no focus needed).

## Runtime layouts (`runtime-layout.mjs`)

- `real`: hard links (same volume, nothing copied) from `MSD_E2E_COMPONENTS` (or
  `MSD_DEV_DATA\components`) to the pinned llama.cpp build and the real models in
  `<data root>\components`.
- `fake`: the app accepts the installer's runtime copy next to it when every pinned server file
  (`crates/msd-components/src/server_files.rs`) has its pinned size. `fake-runtime/launcher.c`
  is a C-runtime-free launcher (3.5 KB) padded to the pinned 10240 bytes of `llama-server.exe`;
  it runs `msd-fake-llama-server.exe` from the same folder with the same arguments in a
  kill-on-close job. The other pinned files are zero files of their sizes; the model files have
  the manifest sizes and the `.sha256` sidecars. Startup checks pass; Verify and Repair would call
  this layout damaged, as they should. The fake server returns 8-value embeddings, so meaning
  search falls back to keywords in this mode.
  Build the launcher with `cl` (CI) or `clang-cl` (dev PC with `scripts/dev-env-xwin.ps1`):
  `clang-cl /O1 /GS- launcher.c /link /NODEFAULTLIB /ENTRY:start /SUBSYSTEM:CONSOLE kernel32.lib`.
- `none`: nothing.

## Tools (moved from the wave-2 scratch folders)

Each connects to a running app (`MSD_E2E_CDP_PORT`, default 9333) and prints what it saw.
Start the app first, for example with `start-app.mjs` (prepares a run folder, starts the app
detached, finishes onboarding, imports the fixtures, prints `READY {...}` with the env to reuse).

| Tool | What it does |
| --- | --- |
| `tools/probe.mjs [shot]` | URL, title, IPC present, text, console errors |
| `tools/look.mjs <shot> [click ...]` | clicks by accessible name, then screenshot, text and controls |
| `tools/ipc.mjs <command> '<json>'` | one Tauri command through the page |
| `tools/search.mjs <shot> "<query>"` | Search screen |
| `tools/ask.mjs <shot> "<question>" [--stop-at=ms] [--stop-after-first=ms]` | Ask with event timings and Stop |
| `tools/ask-fire.mjs`, `tools/waitdone.mjs` | start an answer and return; wait for it later |
| `tools/summary.mjs <shot> "<title>"` | summarize a transcript from Libraries |
| `tools/checks.mjs <step>` | the wave-2 final-fix checks (ready, search, ask, refuse, summary, greek, offline) |
| `tools/allow.mjs`, `fill.mjs`, `switch.mjs`, `reload.mjs`, `scroll.mjs`, `scrollcheck.mjs` | small UI steps |
| `tools/connect-ui.mjs`, `connect-click.mjs` | Connect screen and its preview (fake profile only) |
| `tools/chatbot.mjs`, `members.mjs`, `pickbot.mjs`, `findchat.mjs`, `lastanswer.mjs` | chat profiles, library members, saved chats |
| `mcp-client.mjs --bridge <exe> --app <exe> --work <run folder>` | an assistant through the real bridge |

The soak run (`tests/soak.ps1`) uses `start-app.mjs` and `tests/soak-probe.mjs`.

## Notes

- The app is single instance per user: `run.mjs` waits for another MuteScroll Desktop to exit.
- WebView2 helper processes can hold the run folder for a minute or two after the app quit; a
  new run then uses a new folder next to it.
- `processes()` sees every process with our image names on the PC; on a shared dev PC another
  agent's `llama-server.exe` can show up as left behind. CI runners have no such neighbours.
