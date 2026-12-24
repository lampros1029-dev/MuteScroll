# Builds the MuteScroll Desktop NSIS installer on this PC (lane L7 `package`).
# Uses the xwin dev environment (LLVM + xwin, no Visual Studio). Release builds for users come from
# .github/workflows/desktop-release.yml, which signs when the operator's secrets exist.
#
#   pwsh -NoProfile -File scripts/release/build-installer.ps1 [-TargetDir D:\msd-targets\package]
#        [-Stage D:\msd-tmp\package\stage] [-RuntimeZip <zip> | -RuntimeDir <dir>]
#        [-BundleOnly -CargoArtifacts <cargo json messages>] [-Version <x.y.z>] [-UseMsvc]
#
# -UseMsvc builds with the Visual Studio toolchain already on PATH (GitHub's windows-2025 runner,
# .github/workflows/desktop-installer.yml) instead of the dev PC's LLVM + xwin environment.
#
# -BundleOnly packages the app and bridge already built in the target dir (`tauri bundle`, no UI or
# cargo build). Used when another crate in the shared tree is mid-edit: the release binaries from
# the last good build are bundled, and their cargo JSON messages (-CargoArtifacts) feed the notices.
#
# Steps: UI build -> cargo release builds of the bridge and the app (JSON messages for the notices)
# -> prepare-bundle (runtime from D:\msd-dev-data\components, bridge, licence texts, overlay)
# -> THIRD_PARTY_NOTICES.txt with the licence gate -> tauri build (NSIS) -> SHA256SUMS.
param(
  [string]$TargetDir = "D:\msd-targets\package",
  [string]$Stage = "D:\msd-tmp\package\stage",
  [string]$RuntimeZip = "",
  [string]$RuntimeDir = "",
  # A Visual Studio redist folder (...\VC\Redist\MSVC\<ver>\x64\Microsoft.VC14x.CRT). Without one
  # the local installer has no VC++ DLLs and needs the VC++ runtime on the PC (release builds pass it).
  [string]$VcRedistDir = "",
  [switch]$BundleOnly,
  [string[]]$CargoArtifacts = @(),
  [string]$Version = "",
  [switch]$UseMsvc
)
if ($Version -and $Version -notmatch '^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$') { throw "-Version must look like 1.2.3 or 1.2.3-beta.1" }
$ErrorActionPreference = "Stop"
$desktop = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
Set-Location $desktop
if ($UseMsvc) {
  $env:CARGO_TARGET_DIR = $TargetDir
} else {
  . (Join-Path $desktop "scripts\dev-env-xwin.ps1") -TargetDir $TargetDir
}
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = "3" }
New-Item -ItemType Directory -Force $Stage | Out-Null

function Invoke-Step([string]$Name, [scriptblock]$Body) {
  Write-Host "==> $Name"
  $started = Get-Date
  & $Body
  if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) { throw "$Name failed with exit code $LASTEXITCODE" }
  Write-Host ("    {0} done in {1:n0} s" -f $Name, ((Get-Date) - $started).TotalSeconds)
}

if ($BundleOnly) {
  if (-not $CargoArtifacts) { throw "-BundleOnly needs -CargoArtifacts (the JSON messages of the build that made the binaries)" }
  foreach ($exe in "MuteScrollDesktop.exe", "mutescroll-desktop-mcp.exe") {
    $f = Join-Path $TargetDir "release\$exe"
    if (-not (Test-Path $f)) { throw "$f is missing: build it first" }
    Write-Host ("bundling {0} built {1:yyyy-MM-dd HH:mm}" -f $f, (Get-Item $f).LastWriteTime)
  }
} else {
  Invoke-Step "UI build" { npm run build --prefix ui }
  Invoke-Step "bridge release build" {
    cargo build --release -p msd-bridge --message-format=json-render-diagnostics | Set-Content -Encoding utf8 "$Stage\cargo-bridge.jsonl"
  }
  Invoke-Step "app release build" {
    cargo build --release -p msd-app --features tauri/custom-protocol --message-format=json-render-diagnostics | Set-Content -Encoding utf8 "$Stage\cargo-app.jsonl"
  }
  $CargoArtifacts = @("$Stage\cargo-app.jsonl", "$Stage\cargo-bridge.jsonl")
}

$prepare = @("scripts/release/prepare-bundle.mjs", "--stage", $Stage, "--target-dir", $TargetDir, "--notices", "$Stage\THIRD_PARTY_NOTICES.txt")
if ($RuntimeZip) { $prepare += @("--runtime-zip", $RuntimeZip) }
if ($RuntimeDir) { $prepare += @("--runtime-dir", $RuntimeDir) }
if ($VcRedistDir) { $prepare += @("--vc-redist-dir", $VcRedistDir, "--require-runtime") }
Invoke-Step "prepare bundle" { node @prepare }

if ($Version) {
  # The overlay is merged over src-tauri/tauri.conf.json by `tauri bundle/build --config`.
  node -e "const fs=require('fs');const f=process.argv[1];const o=JSON.parse(fs.readFileSync(f,'utf8'));o.version=process.argv[2];fs.writeFileSync(f,JSON.stringify(o,null,2)+'\n')" "$Stage\tauri.release.json" $Version
  if ($LASTEXITCODE -ne 0) { throw "could not set the version in $Stage\tauri.release.json" }
  Write-Host "    installer version set to $Version in the stage overlay"
}
$overlay = Get-Content "$Stage\tauri.release.json" -Raw | ConvertFrom-Json
$runtimeStage = $overlay.bundle.resources.PSObject.Properties | Where-Object { $_.Value -like "runtime/*" } | Select-Object -First 1
$notices = @("scripts/release/third-party-notices.mjs", "--out", "$Stage\THIRD_PARTY_NOTICES.txt")
foreach ($a in $CargoArtifacts) { $notices += @("--cargo-artifacts", $a) }
if ($runtimeStage) { $notices += @("--runtime-dir", $runtimeStage.Name.TrimEnd("/")) }
Invoke-Step "third-party notices and licence gate" { node @notices }

if ($BundleOnly) {
  Invoke-Step "tauri bundle (NSIS)" { npx --prefix ui tauri bundle --bundles nsis --config "$Stage\tauri.release.json" }
} else {
  Invoke-Step "tauri build (NSIS)" { npx --prefix ui tauri build --bundles nsis --config "$Stage\tauri.release.json" }
}

$version = if ($Version) { $Version } else { node -e "import('./scripts/release/lib.mjs').then(m => console.log(m.appVersion()))" }
$setup = Get-ChildItem (Join-Path $TargetDir "release\bundle\nsis") -Filter "*_$($version)_*-setup.exe" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $setup) { throw "no $version installer under $TargetDir\release\bundle\nsis" }
# Release-style assets: the installer renamed without spaces, THIRD_PARTY_NOTICES.txt, SHA256SUMS
# (and latest.json only when an updater signature exists, which needs the operator's keys, D16).
Invoke-Step "release assets" {
  node scripts/release/release-assets.mjs --bundle-dir (Join-Path $TargetDir "release\bundle\nsis") --out "$Stage\release" `
    --version $version --tag "desktop-v$version" --extra "$Stage\THIRD_PARTY_NOTICES.txt"
}
$hash = (Get-FileHash $setup.FullName -Algorithm SHA256).Hash.ToLower()
Write-Host ("installer: {0} ({1:n1} MB) sha256 {2}" -f $setup.FullName, ($setup.Length / 1MB), $hash)
