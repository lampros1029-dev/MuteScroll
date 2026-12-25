# GitHub Actions only (a throw-away runner; refuses anywhere else, the dev PC included): names the
# WebView2 debugging port for MuteScrollDesktop.exe in the machine policy that WebView2 reads.
# A hosted runner job runs elevated, and there the app's WebView2 browser started without the
# --remote-debugging-port from WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS (tools/cdp-diag.ps1 showed
# its flags), so the native E2E and installer harnesses could not drive the window.
#   pwsh -NoProfile -File tests/e2e-native/tools/ci-webview2-port.ps1 -Port 9333
param([Parameter(Mandatory = $true)][int]$Port)
$ErrorActionPreference = "Stop"
if ($env:GITHUB_ACTIONS -ne "true") { throw "ci-webview2-port.ps1 runs only on a GitHub Actions runner" }
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
Write-Host "elevated: $admin"
$key = "HKLM:\SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments"
New-Item -Path $key -Force | Out-Null
New-ItemProperty -Path $key -Name "MuteScrollDesktop.exe" -Value "--remote-debugging-port=$Port" -PropertyType String -Force | Out-Null
Write-Host "WebView2 policy: MuteScrollDesktop.exe = $((Get-ItemProperty $key).'MuteScrollDesktop.exe')"
