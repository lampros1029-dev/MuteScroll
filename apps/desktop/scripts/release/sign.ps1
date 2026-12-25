# Signs one or more files with signtool and the SSL.com eSigner Cloud Key Adapter (ULTRAPLAN 7.3).
# Build machines only (CI `desktop-release` job); the app never runs PowerShell.
#
# Not usable until the operator buys the certificate (D5) and enters the secrets in the
# `desktop-release` environment (D16). Until then the release workflow skips every signing step.
# Tauri calls this once per binary through bundle.windows.signCommand (%1 = file), including the
# uninstaller through the template's !uninstfinalize.
#
#   pwsh -NoProfile -File scripts/release/sign.ps1 <file> [<file> ...]
# Needs: ES_CERT_THUMBPRINT (the eSigner certificate, loaded by the Cloud Key Adapter).
# Writes one line per signature to MSD_SIGN_LOG (default $env:RUNNER_TEMP\msd-signatures.log),
# which the workflow counts for the eSigner tier (Appendix A row 27).
param(
  [Parameter(Mandatory = $true, ValueFromRemainingArguments = $true)]
  [string[]]$Files
)
$ErrorActionPreference = "Stop"

$thumb = $env:ES_CERT_THUMBPRINT
if (-not $thumb) { throw "ES_CERT_THUMBPRINT is not set; signing needs the eSigner certificate (D5, D16)." }

$signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
  Sort-Object FullName -Descending | Select-Object -First 1
if (-not $signtool) { throw "signtool.exe not found under Windows Kits 10." }

$log = if ($env:MSD_SIGN_LOG) { $env:MSD_SIGN_LOG } elseif ($env:RUNNER_TEMP) { Join-Path $env:RUNNER_TEMP "msd-signatures.log" } else { Join-Path $env:TEMP "msd-signatures.log" }

foreach ($file in $Files) {
  if (-not (Test-Path -LiteralPath $file)) { throw "no such file: $file" }
  & $signtool.FullName sign /fd SHA256 /tr "http://ts.ssl.com" /td SHA256 /sha1 $thumb $file
  if ($LASTEXITCODE -ne 0) { throw "signtool failed ($LASTEXITCODE) for $file" }
  Add-Content -LiteralPath $log -Value $file
}
