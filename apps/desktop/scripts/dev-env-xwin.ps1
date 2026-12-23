# Dev-only build environment for PCs without Visual Studio Build Tools (no admin needed).
# Uses LLVM (clang-cl, lld-link, llvm-lib, llvm-rc) plus Microsoft's CRT and Windows SDK
# files "splatted" by xwin into $XwinRoot. Release builds still use real MSVC in CI.
#
# Usage (dot-source in the shell that runs cargo):
#   . .\scripts\dev-env-xwin.ps1
#   cargo test --workspace
param(
  [string]$XwinRoot = "C:\xwin-cache\xwin",
  [string]$TargetDir = "C:\msd-target"
)

if (-not (Test-Path "$XwinRoot\crt\lib\x86_64\msvcrt.lib")) {
  throw "xwin CRT/SDK not found under $XwinRoot. See docs/desktop/phase1-toolchain-2026-12-19.md."
}
$scoopLlvm = Join-Path $env:USERPROFILE "scoop\apps\llvm\current\bin"
if ((Test-Path $scoopLlvm) -and ($env:PATH -notlike "*$scoopLlvm*")) { $env:PATH = "$scoopLlvm;$env:PATH" }
foreach ($tool in "clang-cl", "lld-link", "llvm-lib", "llvm-rc") {
  if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "$tool not on PATH (scoop install llvm)." }
}

$env:INCLUDE = @(
  "$XwinRoot\crt\include", "$XwinRoot\sdk\include\ucrt", "$XwinRoot\sdk\include\um",
  "$XwinRoot\sdk\include\shared", "$XwinRoot\sdk\include\winrt", "$XwinRoot\sdk\include\cppwinrt"
) -join ";"
$env:LIB = @("$XwinRoot\crt\lib\x86_64", "$XwinRoot\sdk\lib\um\x86_64", "$XwinRoot\sdk\lib\ucrt\x86_64") -join ";"

$env:CC_x86_64_pc_windows_msvc = "clang-cl"
$env:CXX_x86_64_pc_windows_msvc = "clang-cl"
$env:AR_x86_64_pc_windows_msvc = "llvm-lib"
$env:RC = "llvm-rc"
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = "lld-link"
$env:CARGO_TARGET_DIR = $TargetDir
Write-Host "xwin dev env ready: linker lld-link, CC clang-cl, target dir $TargetDir"
