# Elevated and over-the-shoulder installs (R3-M8, ULTRAPLAN 9.1). NEEDS A TEST VM (operator, R3-B8):
# it must run from an elevated prompt, and the over-the-shoulder case needs a second, admin
# account. Refuses to run without -OnTestVm.
#   pwsh -NoProfile -File tests/installer/elevated.ps1 -Installer <setup.exe> -OnTestVm [-Root C:\msd-installer-tests]
#
# What it checks (hooks.nsh MSD_HOOK_GUIINIT / MsdOnInit):
#   A. elevated, silent (/S): the per-user install still goes to the elevated account's
#      %LOCALAPPDATA%\Programs\MuteScrollDesktop (or /D=), writes HKCU of that account, no HKLM
#      uninstall entry, and does not start the app elevated;
#   B. elevated, interactive: the installer shows the "running as administrator" question
#      (msdElevated). The operator answers it; the script records what happened (relaunch as the
#      signed-in user, or continue), and checks that no elevated MuteScrollDesktop.exe keeps running;
#   C. over the shoulder: a standard user's session, UAC credentials of another (admin) account.
#      The operator starts the installer from the standard account; the script, run afterwards in
#      the standard account, checks the app is installed for the standard user, not the admin.
# Exit code 1 when a check fails.
param(
  [Parameter(Mandatory)] [string]$Installer,
  [switch]$OnTestVm,
  [ValidateSet("A", "B", "C")] [string[]]$Cases = @("A", "B"),
  [string]$Root = "C:\msd-installer-tests"
)
if (-not $OnTestVm) {
  Write-Host "elevated.ps1 needs a test VM (an elevated prompt, and a second admin account for case C)."
  Write-Host "Run it there with -OnTestVm. Nothing was changed on this PC."
  exit 2
}
. (Join-Path $PSScriptRoot "common.ps1")
$Installer = (Resolve-Path $Installer).Path
$version = Get-InstallerVersion $Installer
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
$ctx = New-InstallerTest -Name "elevated" -Root $Root
try {
  Assert-CleanMachine $ctx
  if ($Cases -contains "A") {
    Check "A. this prompt is elevated" $isAdmin
    $code = Install-Silent $ctx $Installer
    Check "A. elevated silent install exits 0" ($code -eq 0) "exit $code"
    $state = Get-InstalledState $ctx
    Check "A. installed per user, version recorded in HKCU" ($state.DisplayVersion -eq $version -and $state.InstallPath -eq $ctx.InstallDir)
    Check "A. no HKLM uninstall entry" (-not (Test-Path "HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MuteScroll Desktop"))
    Check "A. the app was not started elevated" (@(Get-Process MuteScrollDesktop -ErrorAction SilentlyContinue).Count -eq 0)
    Check "A. silent uninstall exits 0" ((Uninstall-Silent $ctx @("/DELETEAPPDATA")) -eq 0)
  }
  if ($Cases -contains "B") {
    Check "B. this prompt is elevated" $isAdmin
    Write-Host "B. The installer opens now. Answer the 'running as administrator' question, finish or cancel, then come back here."
    $p = Invoke-WithFakeProfile $ctx { Start-Process -FilePath $Installer -ArgumentList @("/NS", "/D=$($ctx.InstallDir)") -Wait -PassThru }
    Note "B. installer exit $($p.ExitCode)"
    $answer = Read-Host "B. Did the installer show the administrator question (y/n)"
    Check "B. the administrator question was shown" ($answer -match '^[yY]')
    Start-Sleep -Seconds 5
    $elevatedApps = @(Get-Process MuteScrollDesktop -IncludeUserName -ErrorAction SilentlyContinue)
    Note "B. app processes after the install: $(($elevatedApps | ForEach-Object { "$($_.Id) $($_.UserName)" }) -join ', ')"
    Check "B. no elevated MuteScroll Desktop keeps running" ($elevatedApps.Count -eq 0 -or -not $isAdmin) "close the app if the installer started it, then rerun"
    if (Test-Path "$($ctx.InstallDir)\uninstall.exe") { Stop-InstalledApp $ctx | Out-Null; Uninstall-Silent $ctx @("/DELETEAPPDATA") | Out-Null }
  }
  if ($Cases -contains "C") {
    Check "C. this prompt is NOT elevated (the standard account)" (-not $isAdmin)
    $state = Get-InstalledState $ctx
    $expected = Join-Path $env:LOCALAPPDATA "Programs\MuteScrollDesktop"
    Check "C. the install the operator made over the shoulder belongs to this account" ($state.InstallPath -and ($state.InstallPath -eq $expected -or (Test-Path "$($state.InstallPath)\MuteScrollDesktop.exe"))) "$($state.InstallPath)"
  }
} catch {
  Check "test ran to the end" $false $_.Exception.Message
}
exit (Complete-InstallerTest $ctx)
