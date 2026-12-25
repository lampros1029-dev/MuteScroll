# Test harness only (never the app): when the app's window is up but its WebView2 debugging port
# does not answer, says why. Prints, for the WebView2 browser process the app started (its parent
# is -AppPid, so other apps' WebView2 processes are never read): its command line flags, the TCP
# ports it listens on, and any Edge or WebView2 policy that could switch remote debugging off.
#   powershell -NoProfile -File tools/cdp-diag.ps1 -AppPid 1234
param([Parameter(Mandatory = $true)][int]$AppPid)
$ErrorActionPreference = "Continue"
$browsers = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe' AND ParentProcessId=$AppPid")
"webview2 browser processes of the app: $($browsers.Count)"
foreach ($b in $browsers) {
  $flags = [regex]::Matches([string]$b.CommandLine, '--[a-z0-9-]+(=[^ "]+)?') | ForEach-Object Value |
    Where-Object { $_ -notmatch '^--(user-data-dir|webview-exe-name|mojo|field-trial|metrics)' }
  "pid $($b.ProcessId) flags: $($flags -join ' ')"
  $ports = Get-NetTCPConnection -State Listen -OwningProcess $b.ProcessId -ErrorAction SilentlyContinue |
    ForEach-Object { "$($_.LocalAddress):$($_.LocalPort)" }
  "pid $($b.ProcessId) listening: $(if ($ports) { $ports -join ', ' } else { '(none)' })"
}
foreach ($key in 'HKLM:\SOFTWARE\Policies\Microsoft\Edge', 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\WebView2', 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments', 'HKCU:\SOFTWARE\Policies\Microsoft\Edge', 'HKCU:\SOFTWARE\Policies\Microsoft\Edge\WebView2', 'HKCU:\SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments') {
  if (Test-Path $key) {
    $props = (Get-ItemProperty $key).PSObject.Properties | Where-Object { $_.Name -notlike 'PS*' } | ForEach-Object { "$($_.Name)=$($_.Value)" }
    "policy $key : $($props -join '; ')"
  }
}
"WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS in this environment: $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
"harness (and so the app) elevated: $admin"
