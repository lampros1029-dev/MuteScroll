# Silent install, silent reinstall of the same version and silent uninstall (R3-M8, ULTRAPLAN 9.1).
#   pwsh -NoProfile -File tests/installer/silent.ps1 -Installer <setup.exe> [-Root D:\msd-tmp\installer-tests]
# Checks: /S /NS /D= installs per user without a window, a reboot or a shortcut, records the
# version, does not start the app; a second /S of the same version repairs in place; /S
# uninstall removes the app, keeps the data folder and, in the registry, only its place. Fake profile and
# test folders only (common.ps1). Exit code 1 when a check fails.
param(
  [Parameter(Mandatory)] [string]$Installer,
  [string]$Root = "D:\msd-tmp\installer-tests"
)
. (Join-Path $PSScriptRoot "common.ps1")
$Installer = (Resolve-Path $Installer).Path
$version = Get-InstallerVersion $Installer
$ctx = New-InstallerTest -Name "silent" -Root $Root
try {
  Assert-CleanMachine $ctx
  Note "installer $Installer ($version)"
  $startMenu = Join-Path ([Environment]::GetFolderPath("Programs")) "MuteScroll Desktop.lnk"
  $desktopLnk = Join-Path ([Environment]::GetFolderPath("Desktop")) "MuteScroll Desktop.lnk"
  $hadStart = Test-Path $startMenu
  $hadDesktop = Test-Path $desktopLnk

  $sw = [Diagnostics.Stopwatch]::StartNew()
  $code = Install-Silent $ctx $Installer
  Check "silent install exits 0" ($code -eq 0) "exit $code, $([int]$sw.Elapsed.TotalSeconds) s"
  $state = Get-InstalledState $ctx
  Check "app, bridge, runtime and uninstaller are in the chosen folder" ((Test-Path "$($ctx.InstallDir)\MuteScrollDesktop.exe") -and (Test-Path "$($ctx.InstallDir)\mutescroll-desktop-mcp.exe") -and (Test-Path "$($ctx.InstallDir)\uninstall.exe") -and [bool](Get-ChildItem "$($ctx.InstallDir)\runtime" -Recurse -Filter llama-server.exe -ErrorAction SilentlyContinue))
  Check "uninstall entry carries the installer version" ($state.DisplayVersion -eq $version) "$($state.DisplayVersion)"
  Check "HKCU MuteScroll Desktop Version, InstallPath and DataRoot recorded" ($state.Version -eq $version -and $state.InstallPath -eq $ctx.InstallDir -and $state.DataRoot -eq $ctx.DataRoot) "$($state.Version) $($state.InstallPath) $($state.DataRoot)"
  Check "data folder gets the marker and the bridge copy" ((Test-Path (Join-Path $ctx.DataRoot $script:Marker)) -and (Test-Path (Join-Path $ctx.DataRoot "bin\mutescroll-desktop-mcp.exe")))
  Check "/NS: no Start menu or Desktop shortcut was added" (((Test-Path $startMenu) -eq $hadStart) -and ((Test-Path $desktopLnk) -eq $hadDesktop))
  $running = @(Get-Process MuteScrollDesktop -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$($ctx.InstallDir)*" })
  Check "a silent install does not start the app" ($running.Count -eq 0)
  $uninstallString = (Get-ItemProperty $script:UninstKey -ErrorAction SilentlyContinue).UninstallString
  Check "the uninstall entry points at this folder's uninstaller" ($uninstallString -like "*$($ctx.InstallDir)\uninstall.exe*") "$uninstallString"
  Check "per-user install: no HKLM uninstall entry" (-not (Test-Path "HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MuteScroll Desktop"))

  # Same version again, silently (repair in place).
  Remove-Item "$($ctx.InstallDir)\resources\components.toml" -ErrorAction SilentlyContinue
  $code = Install-Silent $ctx $Installer
  Check "silent reinstall of the same version exits 0" ($code -eq 0) "exit $code"
  Check "the reinstall puts back a deleted file" (Test-Path "$($ctx.InstallDir)\resources\components.toml")
  Check "the reinstall keeps the version" ((Get-InstalledState $ctx).DisplayVersion -eq $version)

  $code = Uninstall-Silent $ctx
  Check "silent uninstall exits 0" ($code -eq 0) "exit $code"
  Check "install folder emptied" (-not (Test-Path "$($ctx.InstallDir)\MuteScrollDesktop.exe") -and -not (Test-Path "$($ctx.InstallDir)\uninstall.exe"))
  Check "uninstall entry and the template's HKCU key removed" (-not (Test-Path $script:UninstKey) -and -not (Test-Path $script:ProductKey))
  Check "of our HKCU key only the folder with the kept data stays" (Test-OnlyDataRootLeft $ctx)
  Check "without /DELETEAPPDATA the data folder and its marker stay" (Test-Path (Join-Path $ctx.DataRoot $script:Marker))
  Check "the bridge copy in DATA_ROOT\bin is removed" (-not (Test-Path (Join-Path $ctx.DataRoot "bin\mutescroll-desktop-mcp.exe")))
} catch {
  Check "test ran to the end" $false $_.Exception.Message
}
exit (Complete-InstallerTest $ctx)
