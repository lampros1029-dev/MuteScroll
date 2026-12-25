# Builds the two test installers the upgrade and downgrade tests need (R3-M8): N-1 (default
# 0.1.0) and N (default 0.1.1), with scripts/release/build-installer.ps1 -BundleOnly -Version, from
# release binaries that already exist. Nothing tracked changes: the version goes into the stage
# overlay, every output goes to -TargetRoot and -Out, and the script hashes every file bundling
# could touch (src-tauri/tauri.conf.json, src-tauri/gen, installer, resources, tracked or not)
# before and after. Other paths are left out because other work may edit them meanwhile.
#
#   pwsh -NoProfile -File tests/installer/build-versions.ps1 `
#     -OlderRelease <folder with MuteScrollDesktop.exe and mutescroll-desktop-mcp.exe> -OlderArtifacts <cargo-app.jsonl>,<cargo-bridge.jsonl> `
#     -NewerRelease <folder> -NewerArtifacts <...> [-OlderVersion 0.1.0] [-NewerVersion 0.1.1] `
#     [-TargetRoot D:\msd-targets\ci] [-Out D:\msd-tmp\installer-tests\installers] [-UseMsvc] `
#     [-RuntimeZip <llama.cpp zip>] [-VcRedistDir <VS redist folder>]
#
# Without -RuntimeZip, prepare-bundle looks for the runtime in the dev data folder; a CI runner has
# none, and then the installers carry no llama-server.exe (silent.ps1 checks for it).
# Use two different builds (for example an earlier release build and the current one), so the
# bridge differs and the upgrade really swaps it. The installers are copied to -Out as
# MuteScroll-Desktop-<version>-setup.exe.
param(
  [Parameter(Mandatory)] [string]$OlderRelease,
  [Parameter(Mandatory)] [string[]]$OlderArtifacts,
  [Parameter(Mandatory)] [string]$NewerRelease,
  [Parameter(Mandatory)] [string[]]$NewerArtifacts,
  [string]$OlderVersion = "0.1.0",
  [string]$NewerVersion = "0.1.1",
  [string]$TargetRoot = "D:\msd-targets\ci",
  [string]$Out = "D:\msd-tmp\installer-tests\installers",
  # Visual Studio's toolchain (CI) instead of the dev PC's LLVM + xwin (build-installer.ps1).
  [switch]$UseMsvc,
  # Passed on to build-installer.ps1: the runtime both installers carry, and its VC++ DLLs.
  [string]$RuntimeZip = "",
  [string]$VcRedistDir = ""
)
$ErrorActionPreference = "Stop"
$desktop = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$repo = (Resolve-Path (Join-Path $desktop "..\..")).Path
New-Item -ItemType Directory -Force $Out | Out-Null
$watched = @("apps/desktop/src-tauri/tauri.conf.json", "apps/desktop/src-tauri/gen", "apps/desktop/installer", "apps/desktop/resources")
function Get-WatchedState {
  $files = @(git -C $repo ls-files --cached --others --exclude-standard -- @watched)
  $files | Sort-Object | ForEach-Object {
    $p = Join-Path $repo $_
    if (Test-Path -LiteralPath $p) { "$_ $((Get-FileHash -LiteralPath $p).Hash)" } else { "$_ missing" }
  }
}
$before = @(Get-WatchedState)

foreach ($build in @(
    @{ Version = $OlderVersion; Release = $OlderRelease; Artifacts = $OlderArtifacts },
    @{ Version = $NewerVersion; Release = $NewerRelease; Artifacts = $NewerArtifacts })) {
  $target = Join-Path $TargetRoot "installer-$($build.Version)"
  $stage = Join-Path $Out "stage-$($build.Version)"
  New-Item -ItemType Directory -Force (Join-Path $target "release") | Out-Null
  foreach ($exe in "MuteScrollDesktop.exe", "mutescroll-desktop-mcp.exe") {
    Copy-Item -Force (Join-Path $build.Release $exe) (Join-Path $target "release\$exe")
  }
  Remove-Item -Recurse -Force (Join-Path $target "release\bundle") -ErrorAction SilentlyContinue
  Write-Host "==> installer $($build.Version) from $($build.Release)"
  # In this process (not `pwsh -File`), so the artifact list binds as an array.
  & (Join-Path $desktop "scripts\release\build-installer.ps1") -BundleOnly -TargetDir $target -Stage $stage `
    -CargoArtifacts $build.Artifacts -Version $build.Version -UseMsvc:$UseMsvc -RuntimeZip $RuntimeZip -VcRedistDir $VcRedistDir
  Set-Location $desktop
  $setup = Get-ChildItem (Join-Path $target "release\bundle\nsis") -Filter "*_$($build.Version)_x64-setup.exe" | Select-Object -First 1
  if (-not $setup) { throw "no $($build.Version) installer in $target" }
  $dest = Join-Path $Out "MuteScroll-Desktop-$($build.Version)-setup.exe"
  Copy-Item -Force $setup.FullName $dest
  Write-Host ("installer {0}: {1} ({2:n1} MB) sha256 {3}" -f $build.Version, $dest, ((Get-Item $dest).Length / 1MB), (Get-FileHash $dest).Hash.ToLower())
}

$after = @(Get-WatchedState)
$changed = @(Compare-Object $before $after | ForEach-Object InputObject)
if ($changed.Count) { throw "building the test installers changed the tree: $($changed -join '; ')" }
Write-Host "unchanged after both builds: $($before.Count) files under $($watched -join ', ')"
