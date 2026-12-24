# Finds the newest Visual Studio VC++ redist folder for x64 (msvcp140.dll, vcruntime140.dll,
# vcruntime140_1.dll), for the copies that ship next to llama-server.exe.
#
# vswhere -find lists the folders oldest first: a windows-2025 image with VS 2026 has 14.29, 14.44
# and 14.52. The first match (14.29) next to llama-server.exe makes it crash at start with
# 0xC0000005 (an msvcp140.dll older than 14.40 with binaries built by a newer toolset), and those
# copies win over the PC's own. So the folder is chosen by file version, never by order.
# prepare-bundle.mjs and runtime-gate.mjs deps check the copied DLLs against the same floor.
#
#   pwsh -NoProfile -File scripts/release/find-vc-redist.ps1 [-MinVersion 14.40]
# Prints the folder and its version, and the folder alone on the last line.
param([string]$MinVersion = "14.40")
$ErrorActionPreference = "Stop"

$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
if (-not (Test-Path $vswhere)) { throw "vswhere.exe not found: this machine has no Visual Studio" }
$names = "msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"
$found = & $vswhere -latest -products * -find "VC\Redist\MSVC\*\x64\Microsoft.VC14*.CRT\msvcp140.dll" |
  Where-Object { $_ -notmatch '\\onecore\\' }

$candidates = foreach ($dll in $found) {
  $dir = Split-Path -Parent $dll
  if (@($names | Where-Object { -not (Test-Path (Join-Path $dir $_)) }).Count) { continue }
  $info = (Get-Item $dll).VersionInfo
  [pscustomobject]@{
    Dir     = $dir
    Version = [version]::new($info.FileMajorPart, $info.FileMinorPart, $info.FileBuildPart, $info.FilePrivatePart)
  }
}
foreach ($c in $candidates) { Write-Host "candidate: $($c.Version) $($c.Dir)" }
$best = $candidates | Sort-Object Version -Descending | Select-Object -First 1
if (-not $best) { throw "no VC++ redist folder with $($names -join ', ') found" }
if ($best.Version -lt [version]$MinVersion) {
  throw "the newest VC++ redist folder is $($best.Version) ($($best.Dir)), older than $MinVersion"
}
Write-Host "VC++ redist: $($best.Version) $($best.Dir)"
$best.Dir
