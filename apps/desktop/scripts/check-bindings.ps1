# Compares ui/src/ipc/bindings.ts with the Rust command signatures and structs (R3-M7).
# The check itself is scripts/check-bindings.mjs (Node, no node_modules needed); this wrapper
# keeps the old entry point. Pass -Strict to also fail on optional fields Rust does not send.
param([switch]$Strict)
$ErrorActionPreference = "Stop"
Set-Location (Split-Path -Parent $PSScriptRoot)
$arguments = @("scripts/check-bindings.mjs")
if ($Strict) { $arguments += "--strict" }
node @arguments
exit $LASTEXITCODE
