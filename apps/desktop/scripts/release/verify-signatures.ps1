# Release gate (ULTRAPLAN 7.3): every PE inside the installer must carry a valid Authenticode
# signature with a timestamp, from our signer or from Microsoft (VC++ runtime, WebView2).
# Build machines only. Extracts the installer with 7-Zip, which also lists the $PLUGINSDIR
# plugin DLLs. The uninstaller is written at install time, so it is checked after an install
# (smoke-install.ps1 -Signer "<CN>").
#
#   pwsh -NoProfile -File scripts/release/verify-signatures.ps1 -Installer <setup.exe> -Signer "<CN>"
# Exit code 1 lists every unsigned or wrongly signed file.
param(
  [Parameter(Mandatory = $true)][string]$Installer,
  [Parameter(Mandatory = $true)][string]$Signer,
  [string]$WorkDir = (Join-Path ([System.IO.Path]::GetTempPath()) "msd-verify-signatures")
)
$ErrorActionPreference = "Stop"

$sevenZip = (Get-Command 7z -ErrorAction SilentlyContinue).Source
if (-not $sevenZip) { $sevenZip = "${env:ProgramFiles}\7-Zip\7z.exe" }
if (-not (Test-Path $sevenZip)) { throw "7-Zip not found" }

if (Test-Path $WorkDir) { Remove-Item -Recurse -Force $WorkDir }
New-Item -ItemType Directory -Force $WorkDir | Out-Null
& $sevenZip x -y "-o$WorkDir" $Installer | Out-Null
if ($LASTEXITCODE -ne 0) { throw "7-Zip could not extract $Installer" }

$pe = @(Get-Item $Installer) + @(Get-ChildItem -Recurse -File $WorkDir | Where-Object { $_.Extension -in ".exe", ".dll", ".node" })
$bad = @()
foreach ($file in $pe) {
  $sig = Get-AuthenticodeSignature -LiteralPath $file.FullName
  $subject = if ($sig.SignerCertificate) { $sig.SignerCertificate.Subject } else { "" }
  $ours = $subject -like "*CN=$Signer*"
  $microsoft = $subject -like "*O=Microsoft Corporation*"
  if ($sig.Status -ne "Valid" -or -not ($ours -or $microsoft) -or -not $sig.TimeStamperCertificate) {
    $bad += "$($file.FullName): $($sig.Status) $subject"
  }
}
Write-Host "verify-signatures: $($pe.Count) PE files, $($bad.Count) unsigned or wrongly signed"
$bad | ForEach-Object { Write-Host "  $_" }
if ($bad.Count -gt 0) { exit 1 }
