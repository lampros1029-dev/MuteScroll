# MuteScroll Desktop: installer, updater and release pipeline

Lane L7 `package`, 23 December 2026. Plan: `ULTRAPLAN.md` §7 (packaging), §8.4 (notices), §9.1 (installer rows). Operator gates that still hold: D5 (no certificate is bought), D16 (no signing keys or `desktop-release` environment exist), D24 (Greek strings need the operator's review), D30 (counsel reviews the EULA).

## Files

| Path | What it is |
|---|---|
| `apps/desktop/src-tauri/tauri.conf.json` → `bundle`, `plugins.updater` | NSIS target, per-user install, English and Greek, art, resources, updater endpoints. The rest of the file belongs to lane L5. |
| `apps/desktop/installer/installer.nsi` | Custom NSIS template: the tauri-bundler 2.13.1 template plus the hunks marked `; MSD:` (below). |
| `apps/desktop/installer/upstream/installer.tauri-2.13.1.nsi` | Byte-exact copy of the template inside `@tauri-apps/cli` 2.13.1, for the drift test. |
| `apps/desktop/installer/hooks.nsh` | `NSIS_HOOK_PREINSTALL`, `POSTINSTALL`, `PREUNINSTALL`, `POSTUNINSTALL` and the helper functions (§7.2). |
| `apps/desktop/installer/lang/{English,Greek}.nsh` | Tauri's installer strings plus ours. UTF-8 **without** BOM: tauri-bundler copies these files and writes them with a BOM itself (a second BOM breaks makensis). `hooks.nsh` is included in place, so it keeps its BOM. |
| `apps/desktop/installer/license/eula.{en,el}.txt` | Licence page text, generated from `resources/legal/eula.{en,el}.md` by `prepare-bundle.mjs`. |
| `apps/desktop/installer/art/*.bmp` | Header (150×57) and sidebar (164×314) at 100, 150 and 200%, drawn by `scripts/release/make-installer-art.py`. |
| `apps/desktop/resources/legal/eula.{en,el}.md` | EULA bundled in the app: the Required Notice, the PolyForm Noncommercial 1.0.0 text, the trademark and third-party notes. The Greek file adds a Greek summary and keeps the English text as the official text. |
| `apps/desktop/scripts/release/` | `lib.mjs` (helpers), `prepare-bundle.mjs`, `third-party-notices.mjs`, `fetch-runtime.mjs`, `release-assets.mjs`, `build-installer.ps1`, `smoke-install.ps1`, `sign.ps1`, `verify-signatures.ps1`, `make-installer-art.py`, `release.test.mjs`. Build machines only: the app never runs PowerShell. |
| `.github/workflows/desktop-release.yml` | Manual-dispatch release build in the `desktop-release` environment. |

## What the installer does

- **Per-user**, no admin: `installMode: currentUser`, `RequestExecutionLevel user`.
- **Install folder** `%LOCALAPPDATA%\Programs\MuteScrollDesktop` (D2). Tauri's default would be `%LOCALAPPDATA%\MuteScroll Desktop`, a space away from the data root `%LOCALAPPDATA%\MuteScrollDesktop`. `/D=<folder>` still works for silent installs.
- **Pages**: licence (EULA in the installer language) → reinstall choice (only when a version is already installed) → progress → finish (launch, desktop shortcut). No welcome page and no folder page (§6.10).
- **Languages**: English and Greek, chosen from the Windows display language. Tauri 2.13.1 ships no Greek strings for its own messages (checked in the bundled language table: 24 languages, no Greek; Appendix A row 24), so `customLanguageFiles` points at `installer/lang/Greek.nsh`. NSIS's own Greek MUI strings cover the standard buttons.
- **Files**: `MuteScrollDesktop.exe`, `mutescroll-desktop-mcp.exe` (the bridge, an `externalBin`), `resources\` (help, samples, legal incl. `THIRD_PARTY_NOTICES.txt`, `clients.default.json`, `components.toml`), `runtime\llama-<tag>\` (the llama.cpp Vulkan build, the same relative path as `install_dir` in `components.toml`), `uninstall.exe`.
- **WebView2**: the 1.8 MB bootstrapper is embedded and runs only when WebView2 is missing.
- **PREINSTALL** (`hooks.nsh`): needs 300 MB free on the install drive; closes the app (asks in the UI, closes it when silent), then every `runtime\*\llama-server.exe` and the bridge copy that run from the install folder, through the Windows Restart Manager. While the app runs, it is first asked to quit by itself: the hook starts `MuteScrollDesktop.exe --quit-running` (lane L5), the single-instance plugin hands the flag to the running copy, which stops its runtime servers and exits; the Restart Manager ends whatever still runs after 10 s. The exe is started with the flag only while a copy runs, so an older build without the flag can never open a window. The bridge in `DATA_ROOT\bin` is never ended at install: assistants may hold it.
- **POSTINSTALL**: data root = `MSD_DATA_ROOT` if set (tests), else the folder a previous install recorded, else `%LOCALAPPDATA%\MuteScrollDesktop`. Creates it with the marker file `.mutescroll-desktop-data`; writes `HKCU\Software\MuteScroll\Desktop` (`InstallPath`, `DataRoot`, `Version`); saves the installer language under `HKCU\Software\MuteScroll\MuteScroll Desktop` (without it the uninstaller of a two-language build asks "Please select a language", seen on the first build); copies the bridge to `DATA_ROOT\bin` only when it is absent (the app swaps newer copies by rename, §5.2); adds the Start menu shortcut "MuteScroll Desktop (safe mode)" (`--safe-mode`), except with `/NS` or `/UPDATE`.
- **.onInit**: refuses 32-bit Windows ("MuteScroll Desktop needs 64-bit Windows." with the /desktop link). When the installer runs elevated, it explains that a per-user install would land in the administrator's profile and offers to restart itself unelevated (`nsis_tauri_utils::RunAsUser`, guarded by `/MSDUNELEVATED` so it never loops). Silent installs skip both prompts.
- **PREUNINSTALL**: closes the app (the same `--quit-running` first), the runtime servers and both bridge copies. On a real uninstall (not `/UPDATE`) it runs `mutescroll-desktop-mcp.exe --unregister-assistants` (lane L4) with a 20 s timeout, which removes only our assistant entries from its journal and backups.
- **POSTUNINSTALL** (not on `/UPDATE`): removes the safe-mode shortcut, `DATA_ROOT\bin` (a bridge an assistant still holds is renamed and deleted at the next sign-in through `HKCU\...\RunOnce`, `cmd /c del`, no admin), the WebView2 cache `%LOCALAPPDATA%\xyz.mutescroll.desktop\EBWebView`, `HKCU\Software\MuteScroll\Desktop` and the template's `HKCU\Software\MuteScroll\MuteScroll Desktop` (install folder and language), then `HKCU\Software\MuteScroll` when empty.
- **Data checkbox**: the uninstaller's confirm page shows "Also delete my libraries and downloaded models (X GB)", unchecked. Ticking it, or `/DELETEAPPDATA` for a silent uninstall, deletes `DataRoot` and a moved `ModelsRoot` (HKCU), each only when it holds the marker file and is not a drive root or a profile folder. So a folder the user picked, such as `D:\`, is never wiped. Without the box, libraries, sources, models, chats and logs stay (§7.9).

## Template hunks (`; MSD:` in `installer.nsi`)

1. Default `INSTDIR` → `$LOCALAPPDATA\Programs\${MSD_INSTALL_DIRNAME}`.
2. No `MUI_PAGE_WELCOME`, no `MUI_PAGE_DIRECTORY`.
3. Licence page `MUI_PAGE_LICENSE "$(MsdEulaFile)"` with `LicenseLangString MsdEulaFile` per language, after the language files.
4. `.onInit` calls `MsdOnInit`; `un.onInit` calls `un.MsdOnInit`.
5. `MUI_HEADERIMAGE_RIGHT`; `MUI_CUSTOMFUNCTION_GUIINIT MsdGuiInit` swaps in the 150% or 200% header and finish-page bitmaps by window DPI, so they stay sharp.

`node --test "scripts/release/*.test.mjs"` fails when the template inside the installed CLI differs from `upstream/installer.tauri-2.13.1.nsi`, or when `installer.nsi` differs from upstream in anything but these hunks. After a `@tauri-apps/cli` bump: extract the new template (the test helper `extractEmbeddedTemplate` finds it in `cli.win32-x64-msvc.node`), save it under `upstream/`, re-apply the hunks, and rename the test's expected version.

## Build on this PC

```powershell
Set-Location D:\MuteScroll\apps\desktop
node --test "scripts/release/*.test.mjs"
pwsh -NoProfile -File scripts\release\build-installer.ps1          # target dir D:\msd-targets\package
pwsh -NoProfile -File scripts\release\smoke-install.ps1            # D:\msd-tmp\install-test
pwsh -NoProfile -File scripts\release\screenshot-pages.ps1         # D:\msd-tmp\package\shots
# when another lane's crate is mid-edit: package the last good release binaries
pwsh -NoProfile -File scripts\release\build-installer.ps1 -BundleOnly -CargoArtifacts <cargo json of that build>
```

`build-installer.ps1` dot-sources `scripts\dev-env-xwin.ps1` (LLVM + xwin, no Visual Studio), builds the UI, the bridge and the app in release, stages the runtime from `D:\msd-dev-data\components` (the zip checked against `components.toml`, or the extracted `runtime\llama-<tag>` folder), writes `THIRD_PARTY_NOTICES.txt` and runs the licence gate, then `npx --prefix ui tauri build --bundles nsis --config <stage>\tauri.release.json`. The overlay adds the runtime, the notices and `externalBin` only for this build: in the base config they would make every `cargo build` of `msd-app` fail when the bridge or runtime is not staged. The first `tauri build` downloads tauri-bundler's own NSIS toolchain into `%LOCALAPPDATA%\tauri` (NSIS 3.13 and `nsis_tauri_utils` 0.6.1 from github.com/tauri-apps, hash-pinned by the bundler; Appendix A row 23) and the WebView2 bootstrapper.

Do not point two checkouts of `apps/desktop` at the same cargo target dir. Cargo hashes workspace crates by their path relative to the workspace root, so a second checkout reuses the first one's `msd-*` artifacts whenever its files look older, and the build mixes code from both trees.

The trimmed runtime keeps `llama-server.exe` and what it loads (`llama-server-impl`, `llama`, `llama-common`, `mtmd`, `ggml`, `ggml-base`, `libomp`, the `ggml-cpu-*` and `ggml-vulkan` backends, licence files, and in CI the VC++ DLLs): 57 MB of the zip's 77 MB. The import tables of the b13465 build were read to choose the list, and the trimmed folder answers `llama-server.exe --version`. `--full-runtime` keeps everything.

`smoke-install.ps1` runs three silent cycles in test folders and writes `D:\msd-tmp\package\smoke-report.txt`:
1. install, start the installed app, seed fake assistant configs, uninstall **while the app runs**, keeping data: the app must quit by itself (exit code 0, so `--quit-running` worked rather than the Restart Manager), `--unregister-assistants` must remove our marked entry from Cursor, Codex and Claude Desktop while other servers, settings and comments stay, a foreign `mutescroll-library` entry without our marker (VS Code) must stay byte for byte, and a backup of each changed file must exist under `DATA_ROOT\backups\clients`;
2. install, uninstall with `/DELETEAPPDATA`: the marked data folder goes;
3. install, delete the marker, uninstall with `/DELETEAPPDATA`: the folder stays.

It points `MSD_DATA_ROOT`, `CLAUDE_CONFIG_DIR`, `CODEX_HOME` and `HOME` at test folders for the whole run and `USERPROFILE`, `APPDATA` and `LOCALAPPDATA` at a fake profile for the app and the uninstaller (the bridge resolves assistant configs from those), hashes the real assistant configs before and after (read only) to prove they were not touched, passes `/NS` so no shortcut lands on the real Desktop or Start menu, and copies the dev WebView2 cache aside and back.

## Results on this PC, 23–24 December 2026

- `node --test "scripts/release/*.test.mjs"`: 29 tests pass (config, template drift against the CLI binary, language keys and placeholders, copy rules, hooks guards incl. the quit-before-close order and the bounded wait, BMP sizes, overlay merge, licence gate on the UI's npm closure, notices layout, runtime trim list, release asset names, `latest.json` shape against `apps/web`, `SHA256SUMS`, workflow triggers and guards, the test scripts' fake profile, every script parses).
- 23 Dec: the working tree did not build for most of the day (`msd-engine`, then `msd-mcp` mid-edit), so the first installer came from the committed tree (`git archive HEAD`, c44571a) plus this lane's files: 18.09 MiB, smoke test 58 passed.
- 23 Dec, 23:08–23:31: the whole working tree built in release (`cargo build --release -p msd-bridge -p msd-app --features tauri/custom-protocol`, 24 min with 2 jobs). `msd-components` then broke for a while (`windows-sys` feature `Win32_System_Power` missing), so `build-installer.ps1 -BundleOnly` packaged those binaries with `tauri bundle`: `MuteScroll Desktop_0.1.0_x64-setup.exe`, 22.04 MiB, notices for 330 crates, 13 npm packages and 3 components, 0 licence problems. The local build bundles no VC++ DLLs (this PC has them; CI adds them with `--vc-redist-dir`).
- **Uninstaller hang found and fixed (24 Dec):** the first smoke run with the app running hung the silent uninstaller for 15 minutes. `--quit-running` had worked (the app exited with code 0), but the wait loop polled one Restart Manager session, which kept reporting the app after it exited, and its counter shared `$3` with `RmGetList`'s reboot-reasons output, so it never timed out. `MsdImageRunning` now opens a fresh session per poll and the counter is `$R7`; a test pins both.
- 24 Dec, 01:00–02:05: `build-installer.ps1` (the full path, `npx --prefix ui tauri build --bundles nsis`) built the current working tree: `MuteScroll Desktop_0.1.0_x64-setup.exe`, 22.13 MiB, sha256 `283000d874a17fa65cb73a0b1237c6eb39daf6deffcaa0a597de8530c50a0516`, copied as `MuteScrollDesktop_0.1.0_x64-setup.exe` with `SHA256SUMS` to `D:\msd-tmp\package\stage\release` (no `latest.json`: no updater keys). The app crate took 23 min and `tauri build` relinked it once more (16 min) because its `beforeBuildCommand` rebuilt the UI.
- `smoke-install.ps1` on that installer: **76 passed, 0 failed** (1 skip: signatures, the build is unsigned). Highlights: all 49 files of `resources\` (help, samples, legal, `clients.default.json`, `components.toml`) installed byte for byte, plus the generated `THIRD_PARTY_NOTICES.txt`; the installed bridge answers `--version`; the bundled `llama-server.exe --version` answers (build 13465); the installed app opens its window and renders the onboarding screen from the bundled frontend (read through the test-only WebView2 debugging port); uninstalling while the app runs makes it quit by itself (exit code 0, its log reads "asked to quit by the installer", "exiting", "assistant pipe stopped"; the silent uninstall took 6 s in the last runs, 73 s once while other lanes were compiling); `--unregister-assistants` removed our marked entry from the fake Cursor, Codex and Claude Desktop configs, kept other servers, settings and the TOML comment, left a foreign `mutescroll-library` entry without our marker (VS Code) byte for byte, and kept 4 backups under `DATA_ROOT\backups\clients`; the real assistant configs hashed the same before and after; `/DELETEAPPDATA` deletes the marked data folder and keeps an unmarked one. NSIS resolved `$LOCALAPPDATA` from the process environment, so the fake profile also kept the uninstaller away from the dev WebView2 cache.
- Single instance on a shared dev PC: while another lane's dev build runs (for example `D:\msd-targets\mcp\debug\MuteScrollDesktop.exe`), a new launch of the installed app hands over to it and exits 0 (one run failed that way). The smoke test now waits up to 10 minutes for other copies to end and otherwise skips the start, render and quit checks with a note; it never stops another copy. The reverse also holds: a dev build started while the test's installed app runs hands over to the installed app.
- The installed app's console shows Astryx inline styles blocked by the CSP (`style-src 'self'`); AGENTS.md records `style-src 'unsafe-inline'` as the allowed exception (request to L5 below).
- A second WebView2 host on the same profile fails with HRESULT 0x8007139F when a dev build already uses `xyz.mutescroll.desktop\EBWebView`; the smoke test gives the installed app its own `WEBVIEW2_USER_DATA_FOLDER`.
- Screenshots (`screenshot-pages.ps1`, 100% scaling, Greek Windows, in `D:\msd-tmp\package\shots3`): installer licence page with the Greek EULA and the brand block; the English licence page from an English-only test copy of the same rendered NSIS script (makensis on a copy with the Greek lines removed; not a release artifact); uninstaller confirm page in English and in Greek with "Also delete my libraries and downloaded models (1 MB)" / "Διαγραφή και των βιβλιοθηκών και των μοντέλων μου (1 MB)" unchecked; installed app onboarding with the hardware card. The script waits until the page's controls exist before capturing (a blank capture was seen otherwise). Not done: 150% and 200% scaling (needs a display-scale change on this PC) and the operator sign-off (Phase 9 stop condition). A real installer shows the Windows display language; there is no language selector.

## Release assets (`release-assets.mjs`)

Tauri names the installer after `productName` (`MuteScroll Desktop_<v>_x64-setup.exe`), and GitHub turns spaces in asset names into dots, which would break the URL in `latest.json` and the names in `SHA256SUMS`. `release-assets.mjs` therefore collects the assets into one folder: `MuteScrollDesktop_<v>_x64-setup.exe` (the name `apps/web/src/lib/desktop-release.ts` expects), its `.sig` when the updater keys exist, the extras (runtime zip, `THIRD_PARTY_NOTICES.txt`, the npm SBOM) and `SHA256SUMS` over all of them. With a `.sig` it also writes `latest.json` for the GitHub fallback endpoint, in the same Tauri v2 shape the web feed serves (`version`, `notes`, `pub_date`, `platforms.windows-x86_64 {url, signature}`, `rollout_pct`), always with `rollout_pct` 0 (7.5: the immutable GitHub copy never drives a staged rollout). Without a signature nothing is announced. `SHA256SUMS.minisig` needs the operator's manifest key (D16) and is not produced yet.

## Release in CI (`desktop-release.yml`)

Manual dispatch only, with the tag (`desktop-vX.Y.Z`, `-rc.N`, `-beta.N`) and a `draft_release` switch. Checks that the tag matches the app version and, for a draft release, that the tag is on `main` (Phase 9 todo 6). Then: UI build, release tests, the runtime zip from `components.toml` with its SHA-256 checked (`fetch-runtime.mjs`), cargo release builds with JSON messages, the VC++ runtime DLLs from the runner's VS redist folder next to `llama-server.exe`, the notices and licence gate, `prepare-bundle.mjs`, `tauri build`, SHA256SUMS, `npm sbom` for the UI, an artifact attestation, the artifact upload, and with `draft_release` a **draft** GitHub release (pre-releases with `--prerelease --latest=false`, §7.4), followed by the "latest" guard, which reports the tag `releases/latest` resolves to and warns when it is not a `desktop-v*` app release. The workflow never publishes. After the manual publish (Phase 11, its own operator YES), run the same guard by hand: `gh api repos/lampros1029-dev/MuteScroll/releases/latest --jq .tag_name` must start with `desktop-v`, and every non-app release on this repo must be created with `--latest=false`.

Secrets and variables the operator enters in the `desktop-release` environment (D16, not created yet):

| Name | Kind | Used for |
|---|---|---|
| `ES_USERNAME`, `ES_PASSWORD`, `ES_TOTP_SECRET`, `ES_CERT_THUMBPRINT` | secrets | SSL.com eSigner Authenticode signing (D5) |
| `DESKTOP_SIGNER_CN` | variable | the signer name `verify-signatures.ps1` requires |
| `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | secrets | updater artifact signatures |
| `TAURI_UPDATER_PUBKEY` | variable | the matching public key, compiled into the app by the overlay |

Every signing step runs only when its secrets exist. The eSigner setup step is a deliberate hard stop (`throw`) until the Cloud Key Adapter install is written with the real certificate: a half-configured signer must never produce a release.

## Updater

`plugins.updater`: primary `https://mutescroll.xyz/desktop/latest.json`, fallback `https://github.com/lampros1029-dev/MuteScroll/releases/latest/download/latest.json`, `windows.installMode: passive`, `requireSignedVersion: true` (rejects an old signed build announced under a newer version). `pubkey` is the placeholder `MINISIGN_PUBLIC_KEY_PENDING_OPERATOR_D16`, so no update can verify and none installs. `createUpdaterArtifacts` stays `false`; the release overlay turns it on and sets the real key only when `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_UPDATER_PUBKEY` exist. Keys are not generated by any agent (D16). The rollout bucket, the 7-day fallback rule and the kill switches (§7.5) belong to `src-tauri/src/update.rs` (lane L5) and `apps/web` (lane L8).

## Third-party notices

`third-party-notices.mjs` lists exactly what the release build compiled (cargo's `compiler-artifact` messages, so no network and no Linux-only crates), the UI's production npm closure, the runtime and models from `components.toml`, and the installer pieces (NSIS, `nsis_tauri_utils`, the WebView2 bootstrapper). Licence texts come from each package's own files and are printed once each. The gate allows MIT, MIT-0, Apache-2.0 (and WITH LLVM-exception), BSD-2/3-Clause, 0BSD, ISC, Zlib, MPL-2.0, Unicode, CC0, Unlicense, BSL-1.0, CDLA-Permissive-2.0, BlueOak, PSF and SQLite's blessing; GPL, AGPL, LGPL-only, SSPL and non-commercial licences fail the release. The notices file is bundled as `resources\legal\THIRD_PARTY_NOTICES.txt` and is also the source for `/desktop/notices` (lane L8).

## Signing (D5, not bought)

`sign.ps1` wraps `signtool sign /fd SHA256 /tr http://ts.ssl.com /td SHA256 /sha1 <thumbprint>` for the eSigner Cloud Key Adapter and logs each signature for the eSigner tier count. Tauri calls it through `bundle.windows.signCommand` (object form, set by the overlay) for every binary, the NSIS plugin DLLs (the 2.13.1 template's `signed_plugins_path`) and the uninstaller (`!uninstfinalize`, set by the bundler when a sign command exists; Appendix A row 29 and amendment 5 still need a signed test build to confirm). `verify-signatures.ps1` extracts the installer with 7-Zip and requires a valid, timestamped signature from our signer or Microsoft on every PE.

## Requests to other lanes

- **L2 runtime**: look for the runtime in the app's resource folder first (`<exe dir>\runtime\llama-<tag>\`, where the installer puts it), then in `components_dir`. When the user moves the models folder, write the marker file `.mutescroll-desktop-data` into the new folder and set `HKCU\Software\MuteScroll\Desktop\ModelsRoot`, so the uninstaller can find it and its guard lets it delete only that folder.
- **L2 runtime**: the bundled runtime is the trimmed server set above; a verify or repair step should check those files, not the full zip listing.
- **L4 mcp**: keep the bridge binary named `mutescroll-desktop-mcp` (`prepare-bundle.mjs` also accepts the old `msd-bridge` and takes the newer file) and keep `--unregister-assistants` free of stdin reads; the uninstaller ends it after 20 s. (`--unregister-assistants` landed on 23 Dec and the smoke test exercises it through the uninstaller.)
- **L5 shell**: read bundled files through the resource directory (`resources\help`, `resources\samples`, `resources\legal`). Keep `--quit-running` handled before any window is created, in both the first launch and the second-instance callback (the hooks rely on that). Configure the deep-link plugin (`mutescroll-desktop`) so the template registers the protocol.
- **L5 shell**: the installed release build logs "Applying inline style violates the following Content Security Policy directive 'style-src 'self''" in its page console (Astryx sets inline styles). `apps/desktop/AGENTS.md` records `style-src 'unsafe-inline'` as the only allowed CSP exception; the CSP in `tauri.conf.json` (`app.security`) is L5's to change.
- **Integrator**: the workspace `Cargo.toml` and lane ownership mean any crate mid-edit breaks `tauri build` for everyone; `build-installer.ps1 -BundleOnly` is the fallback this lane used. After a combined `cargo build -p msd-bridge -p msd-app`, the next `-p msd-app` build in the same target dir recompiled third-party crates (tauri-utils, muda, hyper and more; about 25 minutes here), most likely because the two invocations resolve different dependency features. CI builds the two in separate steps, as `build-installer.ps1` does; local runs should do the same.
