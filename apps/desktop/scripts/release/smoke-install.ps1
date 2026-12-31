# Installs, starts and uninstalls a built MuteScroll Desktop installer silently, in test folders
# (lane L7 `package`, ULTRAPLAN 7.9 / 9.1 installer rows). Build machines and test PCs only.
#
#   pwsh -NoProfile -File scripts/release/smoke-install.ps1 [-Installer <setup.exe>]
#
# Three cycles:
#   1. install, start the installed app, seed fake assistant configs, uninstall while the app
#      runs, keeping data -> the app quits by itself (--quit-running), only our assistant
#      entries are removed, the data folder stays
#   2. install, uninstall with /DELETEAPPDATA                            -> data folder removed
#   3. install, delete the marker file, uninstall with /DELETEAPPDATA    -> data folder kept (guard)
# The data root is a test folder (MSD_DATA_ROOT, which the hooks, the app and the bridge read).
# /NS keeps the real Desktop and Start menu free of shortcuts. The app and the uninstaller run
# with a fake profile (USERPROFILE, APPDATA, LOCALAPPDATA, CODEX_HOME, CLAUDE_CONFIG_DIR, HOME),
# so the bridge's `--unregister-assistants` only ever sees the seeded test configs. The real
# assistant configs are hashed before and after (read only) to prove they were not touched
# (~\.claude.json is left out: running Claude Code sessions rewrite it all the time, and the
# Claude Code entry is only removed through its own CLI when the journal recorded one).
# The uninstaller removes %LOCALAPPDATA%\xyz.mutescroll.desktop\EBWebView (the WebView2 cache that
# dev runs share with installed builds), so the script copies it aside first and puts it back.
# With -Signer "<CN>" (signed builds, D5) it also requires a valid, timestamped signature from that
# signer on the installed uninstall.exe, the app, the bridge and llama-server.exe: the uninstaller
# is written at install time, so verify-signatures.ps1 cannot see it inside the installer.
# Exit code 1 when a check fails.
param(
  [string]$Signer = "",
  [string]$Installer = "",
  [string]$InstallDir = "D:\msd-tmp\install-test",
  [string]$DataRoot = "D:\msd-tmp\install-test-data",
  [string]$FakeHome = "D:\msd-tmp\install-test-home",
  [string]$Report = "D:\msd-tmp\package\smoke-report.txt",
  [int]$RunSeconds = 20,
  [int]$RenderSeconds = 90,
  [int]$DebugPort = 9333,
  [int]$WaitForOtherAppSeconds = 600,
  [string]$Screenshot = "D:\msd-tmp\package\installed-app.png",
  # Cycle 2 moves the (empty) models folder here through the app, then /DELETEAPPDATA must remove it.
  [string]$MovedModels = "D:\msd-tmp\install-test-models"
)
$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [Text.Encoding]::UTF8 # node prints the page text (Greek) in UTF-8
$UninstKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MuteScroll Desktop"
$MsdKey = "HKCU:\Software\MuteScroll\Desktop"
$Marker = ".mutescroll-desktop-data"
$OurKey = "mutescroll-library"
$OurMarker = "--managed-by=mutescroll-desktop"
$results = New-Object System.Collections.Generic.List[string]
$failed = 0

function Check([string]$Name, [bool]$Ok, [string]$Detail = "") {
  $line = "{0} {1}{2}" -f ($(if ($Ok) { "PASS" } else { "FAIL" })), $Name, $(if ($Detail) { " ($Detail)" } else { "" })
  $script:results.Add($line)
  Write-Host $line
  if (-not $Ok) { $script:failed++ }
}
function Note([string]$Text) { $script:results.Add($Text); Write-Host $Text }

# One command of the running app through its page's IPC (scripts/release/ipc-probe.mjs).
function Invoke-AppCommand([string]$Command, [hashtable]$Arguments = @{}, [int]$Seconds = 60) {
  $json = ($Arguments | ConvertTo-Json -Compress -Depth 5)
  if (-not $Arguments.Count) { $json = "{}" }
  $out = @(node (Join-Path $PSScriptRoot "ipc-probe.mjs") $DebugPort $Command $json $Seconds 2>&1 | ForEach-Object { "$_" })
  $line = $out | Where-Object { $_.StartsWith("{") } | Select-Object -Last 1
  try { return ($line | ConvertFrom-Json) } catch { return [pscustomobject]@{ ok = $false; error = ($out -join " ") } }
}

# Start the installed app with the fake profile and the WebView2 debugging port.
function Start-InstalledApp {
  $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $FakeHome "WebView2"
  $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$DebugPort"
  $p = Invoke-WithFakeProfile { Start-Process -FilePath "$InstallDir\MuteScrollDesktop.exe" -PassThru -RedirectStandardError (Join-Path $FakeHome "app-stderr.txt") }
  Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER, Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
  return $p
}

if (-not $Installer) {
  $Installer = (Get-ChildItem "D:\msd-targets\package\release\bundle\nsis" -Filter "*-setup.exe" |
      Sort-Object LastWriteTime -Descending | Select-Object -First 1).FullName
}
if (-not (Test-Path $Installer)) { throw "installer not found: $Installer" }
if (Test-Path $UninstKey) {
  $existing = (Get-ItemProperty $UninstKey).InstallLocation
  if ($existing -and ($existing.Trim('"') -ne $InstallDir)) { throw "MuteScroll Desktop is already installed in $existing; refusing to touch it." }
}
# After a real uninstall that kept the data, only the places of the library and the models are left.
if (Test-Path $MsdKey) {
  $kept = Get-ItemProperty $MsdKey
  if ($kept.DataRoot -ne $DataRoot -or ($kept.ModelsRoot -and $kept.ModelsRoot -ne $MovedModels)) {
    throw "This account remembers the data of a real MuteScroll Desktop ($($kept.DataRoot) $($kept.ModelsRoot)); refusing to touch it."
  }
}
# A shell inside a packaged app has its own copy of HKCU and does not see the key above. The
# shortcut is there all the same (this script installs with /NS and never makes one).
$link = Join-Path ([Environment]::GetFolderPath("Programs")) "MuteScroll Desktop.lnk"
if (Test-Path $link) { throw "MuteScroll Desktop is installed for this account ($link); refusing to touch it." }
foreach ($dir in $InstallDir, $DataRoot, $FakeHome) { if (Test-Path $dir) { Remove-Item -Recurse -Force $dir } }
New-Item -ItemType Directory -Force $FakeHome, (Split-Path $Report) | Out-Null

# Fake profile for the app, the bridge and the uninstaller.
$FakeProfile = Join-Path $FakeHome "profile"
$FakeAppData = Join-Path $FakeProfile "AppData\Roaming"
$FakeLocal = Join-Path $FakeProfile "AppData\Local"
$FakeCodex = Join-Path $FakeProfile ".codex"
New-Item -ItemType Directory -Force $FakeAppData, $FakeLocal, $FakeCodex | Out-Null
$fakeProfileEnv = @{
  USERPROFILE = $FakeProfile
  APPDATA = $FakeAppData
  LOCALAPPDATA = $FakeLocal
}

# Test-only environment for the whole run (installer included).
$saved = @{}
$testEnv = @{
  MSD_DATA_ROOT = $DataRoot
  CLAUDE_CONFIG_DIR = Join-Path $FakeProfile ".claude"
  CODEX_HOME = $FakeCodex
  HOME = $FakeProfile
}
foreach ($k in $testEnv.Keys) { $saved[$k] = [Environment]::GetEnvironmentVariable($k); [Environment]::SetEnvironmentVariable($k, $testEnv[$k]) }

# Runs the block with USERPROFILE, APPDATA and LOCALAPPDATA pointing at the fake profile; child
# processes started inside it inherit that environment.
function Invoke-WithFakeProfile([scriptblock]$Body) {
  $before = @{}
  foreach ($k in $fakeProfileEnv.Keys) { $before[$k] = [Environment]::GetEnvironmentVariable($k); [Environment]::SetEnvironmentVariable($k, $fakeProfileEnv[$k]) }
  try { & $Body } finally { foreach ($k in $before.Keys) { [Environment]::SetEnvironmentVariable($k, $before[$k]) } }
}

# The real assistant configs, hashed (read only) so the report proves nothing touched them.
$realConfigs = @(
  (Join-Path $env:USERPROFILE ".cursor\mcp.json"),
  (Join-Path $env:USERPROFILE ".codex\config.toml"),
  (Join-Path $env:APPDATA "Code\User\mcp.json"),
  (Join-Path $env:APPDATA "Claude\claude_desktop_config.json")
)
function Get-RealConfigState {
  $realConfigs | ForEach-Object {
    if (Test-Path -LiteralPath $_) { "$_ $((Get-FileHash -LiteralPath $_ -Algorithm SHA256).Hash) $((Get-Item -LiteralPath $_).LastWriteTimeUtc.Ticks)" } else { "$_ absent" }
  }
}
$realBefore = Get-RealConfigState

# Dev WebView2 cache: copy aside, restore at the end.
$webviewDir = Join-Path $env:LOCALAPPDATA "xyz.mutescroll.desktop"
$webviewBackup = Join-Path (Split-Path $Report) "webview-cache-backup"
$hadWebview = Test-Path $webviewDir
if ($hadWebview) {
  if (Test-Path $webviewBackup) { Remove-Item -Recurse -Force $webviewBackup }
  Copy-Item -Recurse -Force $webviewDir $webviewBackup -ErrorAction SilentlyContinue
}

function Write-Utf8([string]$Path, [string]$Text) {
  New-Item -ItemType Directory -Force (Split-Path $Path) | Out-Null
  [IO.File]::WriteAllText($Path, $Text, (New-Object Text.UTF8Encoding($false)))
}

# Assistant configs in the fake profile: our marked entry next to other servers (Cursor, Codex,
# Claude Desktop), and a foreign `mutescroll-library` entry without our marker (VS Code), which
# the uninstaller must leave alone.
$seeded = @{
  Cursor = Join-Path $FakeProfile ".cursor\mcp.json"
  Codex = Join-Path $FakeCodex "config.toml"
  ClaudeDesktop = Join-Path $FakeAppData "Claude\claude_desktop_config.json"
  VsCode = Join-Path $FakeAppData "Code\User\mcp.json"
}
function Seed-AssistantConfigs {
  $ours = "{ ""type"": ""stdio"", ""command"": ""C:\\bin\\mutescroll-desktop-mcp.exe"", ""args"": [""stdio"", ""$OurMarker""] }"
  Write-Utf8 $seeded.Cursor "{`n  ""mcpServers"": {`n    ""other"": { ""command"": ""other.exe"" },`n    ""$OurKey"": $ours`n  }`n}`n"
  Write-Utf8 $seeded.ClaudeDesktop "{`n  ""preferences"": { ""theme"": ""dark"" },`n  ""mcpServers"": {`n    ""$OurKey"": $ours`n  }`n}`n"
  Write-Utf8 $seeded.Codex "# kept comment`nmodel = ""test""`n`n[mcp_servers.other]`ncommand = ""other.exe""`n`n[mcp_servers.$OurKey]`ncommand = 'C:\bin\mutescroll-desktop-mcp.exe'`nargs = [""stdio"", ""$OurMarker""]`n"
  Write-Utf8 $seeded.VsCode "{`n  // the user's own server under our key, without our marker`n  ""servers"": {`n    ""$OurKey"": { ""type"": ""stdio"", ""command"": ""someone-else.exe"" }`n  }`n}`n"
  return (Get-FileHash $seeded.VsCode -Algorithm SHA256).Hash
}

# Screenshot of a window, for the report (PrintWindow renders it even when another window covers it).
function Save-WindowShot([IntPtr]$Handle, [string]$Path) {
  Add-Type -AssemblyName System.Drawing
  if (-not ("MsdWin" -as [type])) {
    Add-Type -Name MsdWin -Namespace "" -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool GetWindowRect(System.IntPtr h, out RECT r);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool PrintWindow(System.IntPtr h, System.IntPtr hdc, uint flags);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
public struct RECT { public int Left, Top, Right, Bottom; }
"@
  }
  [MsdWin]::SetProcessDPIAware() | Out-Null
  $r = New-Object MsdWin+RECT
  [MsdWin]::GetWindowRect($Handle, [ref]$r) | Out-Null
  $w = $r.Right - $r.Left; $h = $r.Bottom - $r.Top
  if ($w -le 0 -or $h -le 0) { return }
  $bmp = New-Object System.Drawing.Bitmap $w, $h
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $hdc = $g.GetHdc()
  [MsdWin]::PrintWindow($Handle, $hdc, 2) | Out-Null # PW_RENDERFULLCONTENT
  $g.ReleaseHdc($hdc)
  $bmp.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
  $g.Dispose(); $bmp.Dispose()
}

function Install-Test([string]$Label) {
  $p = Start-Process -FilePath $Installer -ArgumentList @("/S", "/NS", "/D=$InstallDir") -Wait -PassThru
  Check "$Label install exit code 0" ($p.ExitCode -eq 0) "exit $($p.ExitCode)"
  Check "$Label app installed" (Test-Path "$InstallDir\MuteScrollDesktop.exe")
  Check "$Label uninstaller written" (Test-Path "$InstallDir\uninstall.exe")
  Check "$Label uninstall entry in HKCU" (Test-Path $UninstKey)
  $lang = (Get-ItemProperty "HKCU:\Software\MuteScroll\MuteScroll Desktop" -ErrorAction SilentlyContinue)."Installer Language"
  Check "$Label installer language saved for the uninstaller" ([bool]$lang) "$lang"
  $msd = Get-ItemProperty $MsdKey -ErrorAction SilentlyContinue
  Check "$Label HKCU DataRoot recorded" ($msd -and $msd.DataRoot -eq $DataRoot) "$($msd.DataRoot)"
  Check "$Label HKCU InstallPath recorded" ($msd -and $msd.InstallPath -eq $InstallDir) "$($msd.InstallPath)"
  Check "$Label data marker created" (Test-Path (Join-Path $DataRoot $Marker))
}

function Uninstall-Test([string]$Label, [string[]]$ExtraArgs) {
  $uargs = @("/S") + $ExtraArgs
  $started = Get-Date
  $p = Invoke-WithFakeProfile { Start-Process -FilePath "$InstallDir\uninstall.exe" -ArgumentList $uargs -Wait -PassThru }
  # The NSIS uninstaller copies itself to %TEMP% and runs from there: wait for it to finish.
  $deadline = (Get-Date).AddSeconds(120)
  while ((Test-Path "$InstallDir\uninstall.exe") -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
  Start-Sleep -Seconds 2
  Check "$Label uninstaller started" ($p.ExitCode -eq 0) "exit $($p.ExitCode)"
  Check "$Label install folder removed" (-not (Test-Path "$InstallDir\MuteScrollDesktop.exe") -and -not (Test-Path "$InstallDir\uninstall.exe")) ("{0:n0} s" -f ((Get-Date) - $started).TotalSeconds)
  Check "$Label uninstall entry removed" (-not (Test-Path $UninstKey))
  if ($ExtraArgs -contains "/DELETEAPPDATA") {
    Check "$Label HKCU Software\MuteScroll\Desktop removed" (-not (Test-Path $MsdKey))
    Check "$Label HKCU Software\MuteScroll removed" (-not (Test-Path "HKCU:\Software\MuteScroll"))
  } else {
    # The data stays in a folder of the user's choice: a reinstall finds it here.
    $kept = Get-Item $MsdKey -ErrorAction SilentlyContinue
    Check "$Label HKCU holds only the folder with the kept data" ($kept -and $kept.ValueCount -eq 1 -and $kept.GetValue("DataRoot") -eq $DataRoot)
  }
  Check "$Label bridge copy in DATA_ROOT\bin removed" (-not (Test-Path (Join-Path $DataRoot "bin\mutescroll-desktop-mcp.exe")))
}

try {
  Note "installer: $Installer"
  Note "sha256: $((Get-FileHash $Installer -Algorithm SHA256).Hash.ToLower())"
  Note ("size: {0:n2} MiB" -f ((Get-Item $Installer).Length / 1MB))

  # ---- cycle 1: install, run, uninstall while the app runs, keeping data
  Install-Test "1."
  $perLanguage = "en", "el", "es", "de", "fr", "pt" | ForEach-Object { "resources\legal\eula.$_.md", "resources\help\$_\getting-started.md" }
  foreach ($rel in $perLanguage + @("resources\samples\en\sample-interview.txt", "resources\samples\el\sample-talk.txt",
    "resources\clients.default.json", "resources\components.toml")) {
    Check "1. bundled $rel" (Test-Path (Join-Path $InstallDir $rel))
  }
  # every file of apps/desktop/resources is installed, byte for byte
  $resSrc = (Resolve-Path (Join-Path $PSScriptRoot "..\..\resources")).Path
  $resFiles = @(Get-ChildItem $resSrc -Recurse -File)
  $resBad = @($resFiles | Where-Object {
      $dest = Join-Path "$InstallDir\resources" $_.FullName.Substring($resSrc.Length).TrimStart("\")
      -not (Test-Path -LiteralPath $dest) -or (Get-FileHash -LiteralPath $dest).Hash -ne (Get-FileHash -LiteralPath $_.FullName).Hash
    } | ForEach-Object { $_.FullName.Substring($resSrc.Length) })
  Check "1. all $($resFiles.Count) files of resources\ installed unchanged" ($resBad.Count -eq 0) (($resBad | Select-Object -First 5) -join ", ")
  $bridge = Test-Path "$InstallDir\mutescroll-desktop-mcp.exe"
  Check "1. bridge installed next to the app" $bridge
  if ($bridge) {
    Check "1. bridge copied to DATA_ROOT\bin" (Test-Path (Join-Path $DataRoot "bin\mutescroll-desktop-mcp.exe"))
    $ver = & "$InstallDir\mutescroll-desktop-mcp.exe" --version 2>&1 | Out-String
    Check "1. installed bridge answers --version" ($LASTEXITCODE -eq 0 -and $ver -match "\d+\.\d+\.\d+") $ver.Trim()
  }
  $runtime = Get-ChildItem "$InstallDir\runtime" -Recurse -Filter "llama-server.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
  Check "1. llama.cpp runtime bundled" ([bool]$runtime) "$($runtime.FullName)"
  if ($runtime) {
    $rv = & $runtime.FullName --version 2>&1 | Out-String
    Check "1. bundled llama-server answers --version" ($LASTEXITCODE -eq 0) (($rv -split "`n" | Where-Object { $_ -match "version" } | Select-Object -First 1) -replace "\s+$", "")
  }
  Check "1. third-party notices bundled" (Test-Path "$InstallDir\resources\legal\THIRD_PARTY_NOTICES.txt")
  if ($Signer) {
    $signed = @("$InstallDir\uninstall.exe", "$InstallDir\MuteScrollDesktop.exe", "$InstallDir\mutescroll-desktop-mcp.exe")
    if ($runtime) { $signed += $runtime.FullName }
    foreach ($f in $signed) {
      $sig = Get-AuthenticodeSignature -LiteralPath $f
      $subject = if ($sig.SignerCertificate) { $sig.SignerCertificate.Subject } else { "" }
      Check "1. signed by $Signer with a timestamp: $(Split-Path $f -Leaf)" ($sig.Status -eq "Valid" -and $subject -like "*CN=$Signer*" -and [bool]$sig.TimeStamperCertificate) "$($sig.Status) $subject"
    }
  } else {
    Note "SKIP signatures: unsigned build (no -Signer; the certificate is not bought, D5)"
  }

  # WebView2 gets its own user data folder: a dev build running on the same profile holds
  # xyz.mutescroll.desktop\EBWebView with other options, and WebView2 then refuses a second host
  # (HRESULT 0x8007139F, seen on 23 Dec 2026).
  # A test-only remote debugging port lets webview-probe.mjs read what the page shows: the first
  # start on a busy PC can take more than 20 s, and a screenshot alone cannot tell a blank page
  # that is still loading from a broken one.
  # The app is single-instance per user (tauri-plugin-single-instance, keyed on the identifier):
  # while another copy runs, for example a dev build of another lane, a new launch hands its
  # arguments to that copy and exits 0. Wait for such a copy to end; never stop it.
  $others = { @(Get-Process MuteScrollDesktop -ErrorAction SilentlyContinue | Where-Object { -not ($_.Path -and $_.Path.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase)) }) }
  $waitUntil = (Get-Date).AddSeconds($WaitForOtherAppSeconds)
  if ((& $others).Count) { Write-Host "waiting up to $WaitForOtherAppSeconds s for another MuteScroll Desktop to exit: $((& $others | ForEach-Object Path) -join ', ')" }
  while ((& $others).Count -and (Get-Date) -lt $waitUntil) { Start-Sleep -Seconds 5 }
  $blocker = & $others
  $app = $null
  if ($blocker.Count) {
    Note "SKIP 1. start, render and quit checks: another MuteScroll Desktop runs ($(($blocker | ForEach-Object Path) -join ', ')), so a new launch hands over to it (single instance)"
  } else {
    $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $FakeHome "WebView2"
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$DebugPort"
    $app = Invoke-WithFakeProfile { Start-Process -FilePath "$InstallDir\MuteScrollDesktop.exe" -PassThru -RedirectStandardError (Join-Path $FakeHome "app-stderr.txt") }
    Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER, Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
    $deadline = (Get-Date).AddSeconds($RunSeconds)
    $window = $false
    while ((Get-Date) -lt $deadline -and -not $app.HasExited) {
      $app.Refresh()
      if ($app.MainWindowHandle -ne 0) { $window = $true }
      Start-Sleep -Milliseconds 500
    }
    Check "1. installed app still running after $RunSeconds s" (-not $app.HasExited) $(if ($app.HasExited) { "exit $($app.ExitCode)" } else { "pid $($app.Id)" })
    Check "1. installed app opened a window" $window "$($app.MainWindowTitle)"
    Check "1. installed app created its WebView2 profile" (Test-Path (Join-Path $FakeHome "WebView2\EBWebView"))
    if ($app.HasExited) { Note "app stderr: $((Get-Content (Join-Path $FakeHome 'app-stderr.txt') -TotalCount 3) -join ' | ')" }
  }
  if ($app -and -not $app.HasExited) {
    $probeOut = @(node (Join-Path $PSScriptRoot "webview-probe.mjs") $DebugPort $RenderSeconds 2>&1 | ForEach-Object { "$_" })
    $probe = $probeOut | Where-Object { $_.StartsWith("{") } | Select-Object -Last 1
    if (-not $probe) { $probe = $probeOut | Select-Object -Last 1 }
    $view = $null
    try { $view = $probe | ConvertFrom-Json } catch { }
    Check "1. installed app rendered its UI from the bundled frontend" ([bool]$view.rendered) $(if ($view.rendered) { "$($view.chars) characters, starts: $($view.firstLines -join ' / ')" } elseif ($probe) { "$probe; app running: $(-not $app.HasExited)" } else { "no probe output; app running: $(-not $app.HasExited)" })
    foreach ($e in @($view.consoleErrors)) { if ($e) { Note "note: page console error: $e" } }
  }
  if ($app -and -not $app.HasExited -and $Screenshot) { Save-WindowShot $app.MainWindowHandle $Screenshot; Note "screenshot: $Screenshot" }

  # The installed build uses the installer's runtime copy, trusts its bridge, and Verify passes
  # (R3-B3: the integrated tree's lookups, proven on an installed build).
  if ($app -and -not $app.HasExited) {
    $list = Invoke-AppCommand "components_list"
    $rtRow = @($list.value) | Where-Object { $_.id -eq "runtime" } | Select-Object -First 1
    $wantRt = Join-Path $InstallDir "runtime\llama-b13465"
    Check "1. installed app uses the installer's runtime copy" ($list.ok -and $rtRow.status -eq "ready" -and $rtRow.folder -and ((Resolve-Path -LiteralPath $rtRow.folder -ErrorAction SilentlyContinue).Path -eq (Resolve-Path -LiteralPath $wantRt -ErrorAction SilentlyContinue).Path)) "status $($rtRow.status), folder $($rtRow.folder)"
    $verify = Invoke-AppCommand "repair_verify" @{} 120
    Check "1. Verify passes on the installed runtime (23 server files hashed)" ($verify.ok -and $verify.value -eq $true) "$(if ($verify.ok) { $verify.value } else { $verify.error })"
    $bridgeCopy = Join-Path $DataRoot "bin\mutescroll-desktop-mcp.exe"
    $deadline = (Get-Date).AddSeconds(30)
    while (-not (Test-Path $bridgeCopy) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
    $hadAppExe = [Environment]::GetEnvironmentVariable("MSD_APP_EXE")
    [Environment]::SetEnvironmentVariable("MSD_APP_EXE", $null)
    $selfTest = Invoke-WithFakeProfile { & $bridgeCopy --self-test 2>&1 | Out-String }
    $selfExit = $LASTEXITCODE
    [Environment]::SetEnvironmentVariable("MSD_APP_EXE", $hadAppExe)
    $passLines = @(($selfTest -split "`n") | Where-Object { $_ -match "^PASS" }).Count
    Check "1. bridge in DATA_ROOT\bin passes --self-test without MSD_APP_EXE (trusts the installed app)" ($selfExit -eq 0 -and $passLines -ge 4) "exit $selfExit, $passLines PASS lines$(if ($selfExit -ne 0) { ': ' + (($selfTest -split "`n" | Where-Object { $_ -match 'FAIL' } | Select-Object -First 1) -replace '\s+$', '') })"
  }

  $vsCodeHash = Seed-AssistantConfigs
  # The uninstaller's WebView2 cache step, seen from the fake profile (whether NSIS resolves
  # $LOCALAPPDATA through the environment or the user's token is recorded below).
  $fakeWebview = Join-Path $FakeLocal "xyz.mutescroll.desktop\EBWebView"
  New-Item -ItemType Directory -Force $fakeWebview | Out-Null
  Set-Content (Join-Path $fakeWebview "seed.txt") "test cache"
  $realWebviewBefore = Test-Path (Join-Path $webviewDir "EBWebView")

  # Uninstall while the app runs: PREUNINSTALL asks it to quit (--quit-running) before the
  # Restart Manager would end it.
  $appRunning = $app -and -not $app.HasExited
  Uninstall-Test "1." @()
  if ($appRunning) {
    $null = $app.WaitForExit(5000)
    Check "1. running app quit during uninstall" $app.HasExited
    if ($app.HasExited) { Check "1. app quit by itself (exit code 0, not ended by the Restart Manager)" ($app.ExitCode -eq 0) "exit $($app.ExitCode)" }
  }
  if ($app -and -not $app.HasExited) { Stop-Process -Id $app.Id -Force; $null = $app.WaitForExit(10000) }
  $orphans = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase) }
  Check "1. no process left running from the install folder" (-not $orphans) (($orphans | ForEach-Object Name) -join ", ")
  Check "1. data folder kept without /DELETEAPPDATA" (Test-Path (Join-Path $DataRoot $Marker))
  # the app's own logs, kept for the report before cycle 2 deletes the data folder
  $logsCopy = Join-Path (Split-Path $Report) "smoke-app-logs"
  if (Test-Path $logsCopy) { Remove-Item -Recurse -Force $logsCopy }
  if (Test-Path (Join-Path $DataRoot "logs")) { Copy-Item -Recurse (Join-Path $DataRoot "logs") $logsCopy; Note "app logs: $logsCopy" }

  # --unregister-assistants: only our marked entries go, everything else stays
  $cursor = Get-Content $seeded.Cursor -Raw | ConvertFrom-Json
  Check "1. Cursor: our entry removed" (-not ($cursor.mcpServers.PSObject.Properties.Name -contains $OurKey))
  Check "1. Cursor: other server kept" ($cursor.mcpServers.PSObject.Properties.Name -contains "other")
  $claude = Get-Content $seeded.ClaudeDesktop -Raw | ConvertFrom-Json
  Check "1. Claude Desktop: our entry removed" (-not ($claude.mcpServers.PSObject.Properties.Name -contains $OurKey))
  Check "1. Claude Desktop: other settings kept" ($claude.preferences.theme -eq "dark")
  $codex = Get-Content $seeded.Codex -Raw
  Check "1. Codex: our table removed" (-not ($codex -match [regex]::Escape("[mcp_servers.$OurKey]")))
  Check "1. Codex: comment and other server kept" ($codex -match "# kept comment" -and $codex -match "\[mcp_servers\.other\]")
  Check "1. VS Code: foreign entry without our marker kept byte for byte" ((Get-FileHash $seeded.VsCode -Algorithm SHA256).Hash -eq $vsCodeHash)
  $backups = Get-ChildItem (Join-Path $DataRoot "backups\clients") -Recurse -File -ErrorAction SilentlyContinue
  Check "1. a backup was kept for each changed config" (@($backups).Count -ge 3) "$(@($backups).Count) files under DATA_ROOT\backups\clients"

  $fakeWebviewGone = -not (Test-Path (Join-Path $fakeWebview "seed.txt"))
  $realWebviewGone = $realWebviewBefore -and -not (Test-Path (Join-Path $webviewDir "EBWebView"))
  $otherApp = Get-Process MuteScrollDesktop -ErrorAction SilentlyContinue | Where-Object { $_.Path -and -not $_.Path.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase) }
  if ($fakeWebviewGone -or $realWebviewGone) {
    Check "1. WebView2 cache removed" $true $(if ($fakeWebviewGone) { "NSIS resolved LOCALAPPDATA from the environment" } else { "NSIS resolved LOCALAPPDATA from the user profile" })
  } elseif ($otherApp) {
    Note "SKIP 1. WebView2 cache removed: another MuteScroll Desktop holds it ($(($otherApp | ForEach-Object Path) -join ', '))"
  } else {
    Check "1. WebView2 cache removed" $false
  }

  # ---- cycle 2: uninstall with /DELETEAPPDATA removes the marked data folder, and a models
  # folder the app moved (marker plus HKCU ModelsRoot, written by the installed app itself)
  Install-Test "2."
  New-Item -ItemType Directory -Force (Join-Path $DataRoot "sources") | Out-Null
  Set-Content (Join-Path $DataRoot "sources\sample.json") "{}"
  if (Test-Path $MovedModels) { Remove-Item -Recurse -Force $MovedModels }
  $app2 = $null
  if (-not (& $others).Count) {
    $app2 = Start-InstalledApp
    $moved = Invoke-AppCommand "components_move" @{ id = $null; dir = $MovedModels } 120
    Check "2. the app moved the models folder" ($moved.ok) "$(if ($moved.ok) { $MovedModels } else { $moved.error })"
    Check "2. the moved folder got the uninstaller's marker" (Test-Path (Join-Path $MovedModels $Marker))
    $models = (Get-ItemProperty $MsdKey -ErrorAction SilentlyContinue).ModelsRoot
    Check "2. HKCU ModelsRoot points at the moved folder" ($models -and ((Resolve-Path -LiteralPath $models -ErrorAction SilentlyContinue).Path -eq (Resolve-Path -LiteralPath $MovedModels).Path)) "$models"
    $acl = (Get-Acl -LiteralPath $MovedModels).Access | Where-Object { $_.IdentityReference -match "Authenticated Users|Users$|Everyone" }
    Check "2. the moved folder is private (no Users, Authenticated Users or Everyone)" (-not $acl) (($acl | ForEach-Object IdentityReference) -join ", ")
  } else {
    Note "SKIP 2. moved models folder: another MuteScroll Desktop runs"
  }
  Uninstall-Test "2." @("/DELETEAPPDATA")
  if ($app2 -and -not $app2.HasExited) { $null = $app2.WaitForExit(10000) }
  if ($app2 -and -not $app2.HasExited) { Stop-Process -Id $app2.Id -Force; $null = $app2.WaitForExit(10000) }
  Check "2. data folder deleted with /DELETEAPPDATA" (-not (Test-Path $DataRoot))
  if ($app2) { Check "2. moved models folder deleted with /DELETEAPPDATA" (-not (Test-Path $MovedModels)) }

  # ---- cycle 3: no marker, no deletion
  Install-Test "3."
  Remove-Item (Join-Path $DataRoot $Marker)
  Set-Content (Join-Path $DataRoot "keep.txt") "user file"
  Uninstall-Test "3." @("/DELETEAPPDATA")
  Check "3. unmarked data folder kept with /DELETEAPPDATA" (Test-Path (Join-Path $DataRoot "keep.txt"))

  $realAfter = Get-RealConfigState
  Check "real assistant configs untouched (read-only hash check)" (($realBefore -join "`n") -eq ($realAfter -join "`n")) "$(@($realBefore | Where-Object { $_ -notmatch ' absent$' }).Count) present"
}
finally {
  foreach ($k in $saved.Keys) { [Environment]::SetEnvironmentVariable($k, $saved[$k]) }
  if ($hadWebview -and (Test-Path $webviewBackup)) {
    New-Item -ItemType Directory -Force $webviewDir | Out-Null
    Copy-Item -Recurse -Force (Join-Path $webviewBackup "*") $webviewDir -ErrorAction SilentlyContinue
    $results.Add("note: dev WebView2 cache restored to $webviewDir")
  }
  # A run that stopped half way must not leave the test folder as this account's data folder.
  if ((Get-ItemProperty $MsdKey -ErrorAction SilentlyContinue).DataRoot -eq $DataRoot) {
    Remove-Item -Recurse -Force $MsdKey
    $results.Add("note: removed $MsdKey, which this run left behind")
  }
  $leftover = Get-ItemProperty "HKCU:\Software\MuteScroll\MuteScroll Desktop" -ErrorAction SilentlyContinue
  $results.Add("note: HKCU\Software\MuteScroll\MuteScroll Desktop after the run: $(if ($leftover) { 'present (Tauri template keeps it unless app data is deleted)' } else { 'absent' })")
  $results.Add("summary: $($results.Where({ $_ -like 'PASS*' }).Count) passed, $failed failed")
  $results | Set-Content -Encoding utf8 $Report
  Write-Host "report: $Report"
}
if ($failed -gt 0) { exit 1 }
