# Installer tests (R3-M8)

PowerShell 7 scripts that run the real NSIS installer silently, per user, into test folders, with
the fake-profile pattern of `scripts/release/smoke-install.ps1` (`common.ps1`): a test data root
(`MSD_DATA_ROOT`), a fake `USERPROFILE`/`APPDATA`/`LOCALAPPDATA`/`HOME`/`CLAUDE_CONFIG_DIR`/
`CODEX_HOME` for the app, the bridge and the uninstaller, `/NS` (no shortcuts), and the real
assistant configs hashed before and after (read only).

The installer writes its own per-user keys (`HKCU\Software\MuteScroll\Desktop`, the uninstall
entry). The scripts refuse to start when either already exists (a real install on that account)
and remove them at the end if an aborted run left them. Run them on a build or test PC account
without a real MuteScroll Desktop install. Only one MuteScroll Desktop may run per user (single
instance), so the scripts wait for another copy to exit and never stop it.

## Two versions without changing a tracked file

```powershell
pwsh -NoProfile -File tests/installer/build-versions.ps1 `
  -OlderRelease <folder with an earlier release build> -OlderArtifacts <its cargo-app.jsonl>,<its cargo-bridge.jsonl> `
  -NewerRelease <folder with the current release build> -NewerArtifacts <...> `
  -Out D:\msd-tmp\installer-tests\installers          # 0.1.0 and 0.1.1 by default
```

It runs `scripts/release/build-installer.ps1 -BundleOnly -Version <x.y.z>`: the version goes into
the stage overlay (`tauri.release.json`), the binaries keep their Cargo version, and the script
hashes `src-tauri/tauri.conf.json`, `src-tauri/gen`, `installer` and `resources` before and after.
Use two different builds so the bridge differs and the upgrade really swaps it.

## Scripts

| Script | Runs on | What it proves |
| --- | --- | --- |
| `silent.ps1 -Installer N` | this PC | `/S /NS /D=` install (files, version, HKCU keys, no shortcuts, app not started, no HKLM entry), same-version reinstall repairs, `/S` uninstall keeps data and, of the keys, only the place of a data folder the user chose |
| `uninstall-keep-data.ps1 -Installer N` | this PC | a transcript added in the app survives uninstall and is found again after reinstall; `/DELETEAPPDATA` then removes the data folder |
| `downgrade.ps1 -Older N-1 -Newer N` | this PC | with `allowDowngrades` (default true) a silent downgrade finishes, records N-1, keeps the data, and the older app reads the library N wrote; then back to N |
| `upgrade-locked.ps1 -Older N-1 -Newer N` | this PC | N-1 to N while an assistant (`hold-bridge.mjs`) keeps DATA_ROOT\bin's bridge open: the installer closes the app, never ends or replaces the held bridge; N swaps its bridge by rename into `bin\old`, the held session works again without a new initialize, a fresh bridge passes `--self-test`, the next start clears `bin\old`; and the held bridge must not start the app while the installer runs |
| `elevated.ps1 -Installer N -OnTestVm` | test VM (operator) | elevated silent and interactive installs stay per user; over-the-shoulder UAC |
| `second-user.ps1 -Installer N -OnTestVm -Step ...` | test VM with two accounts (operator) | a second account installs and runs its own copy and pipe while the first runs; neither can reach the other's pipe or install folder |

Each script writes a PASS/FAIL report (`<root>\<name>\report.txt`) and exits 1 when a check fails.

On GitHub, `.github/workflows/desktop-installer.yml` runs smoke-install, silent,
uninstall-keep-data, downgrade and upgrade-locked (four times) on a throw-away windows-2025 runner,
where the per-user HKCU keys the installer writes are harmless. `build-installer.ps1 -UseMsvc` and
`build-versions.ps1 -UseMsvc` use the runner's Visual Studio toolchain.
The VM scripts exit 2 without `-OnTestVm` and change nothing.
