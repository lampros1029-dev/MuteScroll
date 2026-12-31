# Shared helpers for the installer tests in this folder (R3-M8). Dot-source it:
#   . (Join-Path $PSScriptRoot "common.ps1")
#   $ctx = New-InstallerTest -Name "silent" [-Root D:\msd-tmp\installer-tests]
#
# Same rules as scripts/release/smoke-install.ps1:
# - the data root is a test folder (MSD_DATA_ROOT, read by the hooks, the app and the bridge);
# - the app, the bridge and the uninstaller run with a fake profile (USERPROFILE, APPDATA,
#   LOCALAPPDATA, HOME, CLAUDE_CONFIG_DIR, CODEX_HOME), so `--unregister-assistants` only ever sees
#   test configs, and the real assistant configs are hashed before and after (read only);
# - /NS keeps the real Desktop and Start menu free of shortcuts;
# - the per-user install writes HKCU\Software\MuteScroll\Desktop and the uninstall entry: the
#   tests refuse to start when either already exists (a real install, or the place of the data it
#   kept), and only a test that was allowed to start removes what it left behind.
$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [Text.Encoding]::UTF8

$script:UninstKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MuteScroll Desktop"
$script:MsdKey = "HKCU:\Software\MuteScroll\Desktop"
$script:MsdRootKey = "HKCU:\Software\MuteScroll"
$script:ProductKey = "HKCU:\Software\MuteScroll\MuteScroll Desktop"
$script:RunOnceKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\RunOnce"
$script:Marker = ".mutescroll-desktop-data"
$script:Results = New-Object System.Collections.Generic.List[string]
$script:Failed = 0
$script:Desktop = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path

function Check([string]$Name, [bool]$Ok, [string]$Detail = "") {
  $line = "{0} {1}{2}" -f ($(if ($Ok) { "PASS" } else { "FAIL" })), $Name, $(if ($Detail) { " ($Detail)" } else { "" })
  $script:Results.Add($line)
  Write-Host $line
  if (-not $Ok) { $script:Failed++ }
}
function Note([string]$Text) { $script:Results.Add("NOTE $Text"); Write-Host "NOTE $Text" }

function New-InstallerTest {
  param([string]$Name, [string]$Root = "D:\msd-tmp\installer-tests", [int]$DebugPort = 9471)
  $base = Join-Path $Root $Name
  if (Test-Path $base) { Remove-Item -Recurse -Force $base -ErrorAction SilentlyContinue }
  if (Test-Path $base) { $base = "$base-$(Get-Date -Format yyyyMMddHHmmss)" }
  $ctx = [ordered]@{
    Name = $Name
    Base = $base
    InstallDir = Join-Path $base "install"
    DataRoot = Join-Path $base "data"
    FakeHome = Join-Path $base "home"
    Report = Join-Path $base "report.txt"
    DebugPort = $DebugPort
    OwnsKeys = $false
  }
  $ctx.Profile = Join-Path $ctx.FakeHome "profile"
  New-Item -ItemType Directory -Force (Join-Path $ctx.Profile "AppData\Roaming"), (Join-Path $ctx.Profile "AppData\Local"), (Join-Path $ctx.Profile ".codex") | Out-Null
  $ctx.FakeProfileEnv = @{
    USERPROFILE = $ctx.Profile
    APPDATA = Join-Path $ctx.Profile "AppData\Roaming"
    LOCALAPPDATA = Join-Path $ctx.Profile "AppData\Local"
  }
  $ctx.TestEnv = @{
    MSD_DATA_ROOT = $ctx.DataRoot
    CLAUDE_CONFIG_DIR = Join-Path $ctx.Profile ".claude"
    CODEX_HOME = Join-Path $ctx.Profile ".codex"
    HOME = $ctx.Profile
  }
  $ctx.SavedEnv = @{}
  foreach ($k in $ctx.TestEnv.Keys) { $ctx.SavedEnv[$k] = [Environment]::GetEnvironmentVariable($k); [Environment]::SetEnvironmentVariable($k, $ctx.TestEnv[$k]) }
  $ctx.RealBefore = Get-RealConfigState
  $ctx.ProcessesBefore = @(Get-OurProcesses | ForEach-Object Id)
  return $ctx
}

# Runs the block with USERPROFILE, APPDATA and LOCALAPPDATA pointing at the fake profile; child
# processes started inside it inherit that environment.
function Invoke-WithFakeProfile($Ctx, [scriptblock]$Body) {
  $before = @{}
  foreach ($k in $Ctx.FakeProfileEnv.Keys) { $before[$k] = [Environment]::GetEnvironmentVariable($k); [Environment]::SetEnvironmentVariable($k, $Ctx.FakeProfileEnv[$k]) }
  try { & $Body } finally { foreach ($k in $before.Keys) { [Environment]::SetEnvironmentVariable($k, $before[$k]) } }
}

function Get-RealConfigState {
  $userHome = [Environment]::GetFolderPath("UserProfile")
  $appData = [Environment]::GetFolderPath("ApplicationData")
  @(
    (Join-Path $userHome ".cursor\mcp.json"),
    (Join-Path $userHome ".codex\config.toml"),
    (Join-Path $appData "Code\User\mcp.json"),
    (Join-Path $appData "Claude\claude_desktop_config.json")
  ) | ForEach-Object {
    if (Test-Path -LiteralPath $_) { "$_ $((Get-FileHash -LiteralPath $_ -Algorithm SHA256).Hash) $((Get-Item -LiteralPath $_).LastWriteTimeUtc.Ticks)" } else { "$_ absent" }
  }
}

function Get-OurProcesses {
  @(Get-Process MuteScrollDesktop, mutescroll-desktop-mcp, llama-server -ErrorAction SilentlyContinue)
}

# Refuses to run next to a real install (its registry keys or another app copy). From then on the
# keys are this test's own.
function Assert-CleanMachine($Ctx, [int]$WaitForOtherAppSeconds = 600) {
  foreach ($key in $script:MsdKey, $script:UninstKey) {
    if (Test-Path $key) {
      $where = (Get-ItemProperty $key -ErrorAction SilentlyContinue).InstallLocation
      throw "$key exists ($where): MuteScroll Desktop is installed on this account, or was and kept its data. These tests need an account without it."
    }
  }
  $deadline = (Get-Date).AddSeconds($WaitForOtherAppSeconds)
  $others = { @(Get-Process MuteScrollDesktop -ErrorAction SilentlyContinue) }
  if ((& $others).Count) { Write-Host "waiting up to $WaitForOtherAppSeconds s for another MuteScroll Desktop to exit (single instance per user)" }
  while ((& $others).Count -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 5 }
  if ((& $others).Count) { throw "another MuteScroll Desktop is still running: $((& $others | ForEach-Object Path) -join ', ')" }
  $Ctx.OwnsKeys = $true
}

function Get-InstallerVersion([string]$Installer) {
  if ((Split-Path $Installer -Leaf) -match '_(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)_') { return $Matches[1] }
  return (Get-Item $Installer).VersionInfo.ProductVersion
}

# Silent per-user install into the test folder. Returns the exit code.
function Install-Silent($Ctx, [string]$Installer, [string[]]$ExtraArgs = @()) {
  $installArgs = @("/S", "/NS") + $ExtraArgs + @("/D=$($Ctx.InstallDir)")
  $p = Invoke-WithFakeProfile $Ctx { Start-Process -FilePath $Installer -ArgumentList $installArgs -Wait -PassThru }
  return $p.ExitCode
}

# Silent uninstall through the installed uninstall.exe (it copies itself to %TEMP% and returns
# at once): waits until the install folder lost it. Returns the exit code.
function Uninstall-Silent($Ctx, [string[]]$ExtraArgs = @()) {
  $uninstaller = Join-Path $Ctx.InstallDir "uninstall.exe"
  if (-not (Test-Path $uninstaller)) { return -1 }
  $uargs = @("/S") + $ExtraArgs
  $p = Invoke-WithFakeProfile $Ctx { Start-Process -FilePath "$($Ctx.InstallDir)\uninstall.exe" -ArgumentList $uargs -Wait -PassThru }
  $deadline = (Get-Date).AddSeconds(120)
  while ((Test-Path $uninstaller) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
  Start-Sleep -Seconds 2
  return $p.ExitCode
}

function Get-InstalledState($Ctx) {
  $u = Get-ItemProperty $script:UninstKey -ErrorAction SilentlyContinue
  $m = Get-ItemProperty $script:MsdKey -ErrorAction SilentlyContinue
  [pscustomobject]@{
    DisplayVersion = $u.DisplayVersion
    Version = $m.Version
    InstallPath = $m.InstallPath
    DataRoot = $m.DataRoot
    AppHash = if (Test-Path "$($Ctx.InstallDir)\MuteScrollDesktop.exe") { (Get-FileHash "$($Ctx.InstallDir)\MuteScrollDesktop.exe").Hash } else { $null }
    BridgeHash = if (Test-Path "$($Ctx.InstallDir)\mutescroll-desktop-mcp.exe") { (Get-FileHash "$($Ctx.InstallDir)\mutescroll-desktop-mcp.exe").Hash } else { $null }
  }
}

# After an uninstall that keeps the data in a folder of the user's choice: our key holds that
# folder and nothing else, so a reinstall finds it.
function Test-OnlyDataRootLeft($Ctx) {
  $key = Get-Item $script:MsdKey -ErrorAction SilentlyContinue
  return [bool]($key -and $key.ValueCount -eq 1 -and $key.GetValue("DataRoot") -eq $Ctx.DataRoot)
}

# Starts the installed app with the fake profile, its own WebView2 folder and the debugging port
# (scripts/release/ipc-probe.mjs and the e2e tools read the page through it).
function Start-InstalledApp($Ctx, [string[]]$AppArgs = @()) {
  $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $Ctx.FakeHome "WebView2"
  $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$($Ctx.DebugPort)"
  try {
    $exe = "$($Ctx.InstallDir)\MuteScrollDesktop.exe"
    $p = Invoke-WithFakeProfile $Ctx {
      if ($AppArgs.Count) { Start-Process -FilePath $exe -ArgumentList $AppArgs -PassThru -RedirectStandardError (Join-Path $Ctx.FakeHome "app-stderr-$(Get-Date -Format HHmmss).txt") }
      else { Start-Process -FilePath $exe -PassThru -RedirectStandardError (Join-Path $Ctx.FakeHome "app-stderr-$(Get-Date -Format HHmmss).txt") }
    }
  } finally {
    Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER, Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -ErrorAction SilentlyContinue
  }
  return $p
}

# Waits until the page answers an IPC command (the first start on a busy PC can take a while).
function Wait-AppReady($Ctx, [int]$Seconds = 120) {
  $deadline = (Get-Date).AddSeconds($Seconds)
  while ((Get-Date) -lt $deadline) {
    $r = Invoke-AppCommand $Ctx "settings_get" @{} 15
    if ($r.ok) { return $true }
    Start-Sleep -Seconds 2
  }
  return $false
}

# One command of the running app through its page's IPC (scripts/release/ipc-probe.mjs).
function Invoke-AppCommand($Ctx, [string]$Command, [hashtable]$Arguments = @{}, [int]$Seconds = 60) {
  $json = if ($Arguments.Count) { $Arguments | ConvertTo-Json -Compress -Depth 5 } else { "{}" }
  $probe = Join-Path $script:Desktop "scripts\release\ipc-probe.mjs"
  $out = @(node $probe $Ctx.DebugPort $Command $json $Seconds 2>&1 | ForEach-Object { "$_" })
  $line = $out | Where-Object { $_.StartsWith("{") } | Select-Object -Last 1
  try { return ($line | ConvertFrom-Json) } catch { return [pscustomobject]@{ ok = $false; error = ($out -join " ") } }
}

# Asks the installed app to quit and waits for it.
function Stop-InstalledApp($Ctx, [int]$Seconds = 45) {
  $exe = "$($Ctx.InstallDir)\MuteScrollDesktop.exe"
  if (Test-Path $exe) { Invoke-WithFakeProfile $Ctx { Start-Process -FilePath $exe -ArgumentList "--quit-running" -Wait -PassThru | Out-Null } }
  $deadline = (Get-Date).AddSeconds($Seconds)
  while ((Get-Process MuteScrollDesktop -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$($Ctx.InstallDir)*" }) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
  return -not (Get-Process MuteScrollDesktop -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$($Ctx.InstallDir)*" })
}

# Ends the test: uninstalls if still installed, removes keys an aborted run left behind, restores
# the environment, checks the real configs and leftover processes, writes the report. Returns the
# exit code for the script.
function Complete-InstallerTest($Ctx) {
  try {
    if (Test-Path (Join-Path $Ctx.InstallDir "uninstall.exe")) {
      Stop-InstalledApp $Ctx | Out-Null
      Uninstall-Silent $Ctx @("/DELETEAPPDATA") | Out-Null
    }
  } catch { Note "cleanup uninstall failed: $($_.Exception.Message)" }
  foreach ($key in $script:MsdKey, $script:ProductKey, $script:UninstKey) {
    if ($Ctx.OwnsKeys -and (Test-Path $key)) { Note "removing $key left by this run"; Remove-Item -Recurse -Force $key -ErrorAction SilentlyContinue }
  }
  if (Test-Path $script:MsdRootKey) {
    $rootKey = Get-Item $script:MsdRootKey
    if ($rootKey.SubKeyCount -eq 0 -and $rootKey.ValueCount -eq 0) { Remove-Item $script:MsdRootKey -ErrorAction SilentlyContinue }
  }
  $runOnce = (Get-ItemProperty $script:RunOnceKey -ErrorAction SilentlyContinue).MuteScrollDesktopBridgeCleanup
  if ($runOnce -and $runOnce -like "*$($Ctx.Base)*") { Note "removing the RunOnce bridge cleanup entry for this run's folder"; Remove-ItemProperty $script:RunOnceKey -Name MuteScrollDesktopBridgeCleanup -ErrorAction SilentlyContinue }
  foreach ($k in $Ctx.SavedEnv.Keys) { [Environment]::SetEnvironmentVariable($k, $Ctx.SavedEnv[$k]) }
  Start-Sleep -Seconds 3
  # Only processes started from this test's folders: other work on the PC may run its own.
  $left = @(Get-OurProcesses | Where-Object { $Ctx.ProcessesBefore -notcontains $_.Id -and $_.Path -and $_.Path.StartsWith($Ctx.Base, [StringComparison]::OrdinalIgnoreCase) })
  Check "no app, bridge or runtime process is left" ($left.Count -eq 0) (($left | ForEach-Object { "$($_.Name) $($_.Id)" }) -join ", ")
  $realAfter = Get-RealConfigState
  Check "real assistant configs unchanged" ((Compare-Object $Ctx.RealBefore $realAfter | Measure-Object).Count -eq 0)
  if ($Ctx.OwnsKeys) { Check "HKCU\Software\MuteScroll\Desktop is gone" (-not (Test-Path $script:MsdKey)) }
  New-Item -ItemType Directory -Force (Split-Path $Ctx.Report) | Out-Null
  $script:Results | Set-Content -Encoding utf8 $Ctx.Report
  $passed = @($script:Results | Where-Object { $_ -like "PASS *" }).Count
  Write-Host ("{0}: {1} passed, {2} failed. Report: {3}" -f $Ctx.Name, $passed, $script:Failed, $Ctx.Report)
  if ($script:Failed) { return 1 } else { return 0 }
}
