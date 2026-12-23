# Regenerates IPC bindings and fails if the committed file drifted.
$ErrorActionPreference = "Stop"
Set-Location (Split-Path -Parent $PSScriptRoot)
Write-Host "check-bindings.ps1 stub: tauri-specta export lands at the Phase 1 contract freeze."
if (-not (Test-Path "ui/src/ipc/bindings.ts")) {
  throw "ui/src/ipc/bindings.ts is missing"
}
