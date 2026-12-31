# Screenshots of the installer's licence page and the uninstaller's confirm page with the data
# checkbox (lane L7 `package`, Phase 9 sign-off material). Build machines and test PCs only.
#
#   pwsh -NoProfile -File scripts/release/screenshot-pages.ps1 [-Installer <setup.exe>]
#        [-UninstallerLanguages 1033,1032,1034,1031,1036,1046] [-OutDir D:\msd-tmp\package\shots]
#
# The installer shows the Windows display language (no language selector), so its page is taken in
# that language only. The uninstaller reads the installer language from HKCU, so each language in
# -UninstallerLanguages is set there before its page is taken. Nothing is installed outside the test
# folders: the installer window is closed on the licence page, before anything is copied, and the
# test install is removed silently at the end. Exit code 1 when a page could not be captured.
param(
  [string]$Installer = "",
  [string]$InstallDir = "D:\msd-tmp\install-test",
  [string]$DataRoot = "D:\msd-tmp\install-test-data",
  [int[]]$UninstallerLanguages = @(1033, 1032, 1034, 1031, 1036, 1046),
  [string]$OutDir = "D:\msd-tmp\package\shots"
)
$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$UninstKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MuteScroll Desktop"
$LangKey = "HKCU:\Software\MuteScroll\MuteScroll Desktop"
$LangNames = @{ 1033 = "en"; 1032 = "el"; 1034 = "es"; 1031 = "de"; 1036 = "fr"; 1046 = "pt" }

if (-not $Installer) {
  $Installer = (Get-ChildItem "D:\msd-targets\package\release\bundle\nsis" -Filter "*-setup.exe" |
      Sort-Object LastWriteTime -Descending | Select-Object -First 1).FullName
}
if (-not (Test-Path $Installer)) { throw "installer not found: $Installer" }
if (Test-Path $UninstKey) {
  $existing = (Get-ItemProperty $UninstKey).InstallLocation
  if ($existing -and ($existing.Trim('"') -ne $InstallDir)) { throw "MuteScroll Desktop is already installed in $existing; refusing to touch it." }
}
New-Item -ItemType Directory -Force $OutDir | Out-Null
$env:MSD_DATA_ROOT = $DataRoot
# The uninstaller runs with a fake profile (the bridge's --unregister-assistants then sees no real
# assistant config), and the dev WebView2 cache it removes is copied aside and put back.
$FakeProfile = Join-Path (Split-Path $OutDir) "shots-profile"
$fakeEnv = @{ USERPROFILE = $FakeProfile; APPDATA = "$FakeProfile\AppData\Roaming"; LOCALAPPDATA = "$FakeProfile\AppData\Local" }
foreach ($d in $fakeEnv.Values) { New-Item -ItemType Directory -Force $d | Out-Null }
function Start-Uninstaller([string[]]$UArgs, [switch]$Wait) {
  $before = @{}
  foreach ($k in $fakeEnv.Keys) { $before[$k] = [Environment]::GetEnvironmentVariable($k); [Environment]::SetEnvironmentVariable($k, $fakeEnv[$k]) }
  try {
    $a = @{ FilePath = "$InstallDir\uninstall.exe"; PassThru = $true; Wait = [bool]$Wait }
    if ($UArgs) { $a.ArgumentList = $UArgs }
    Start-Process @a
  } finally { foreach ($k in $before.Keys) { [Environment]::SetEnvironmentVariable($k, $before[$k]) } }
}
$webviewDir = Join-Path $env:LOCALAPPDATA "xyz.mutescroll.desktop"
$webviewBackup = Join-Path (Split-Path $OutDir) "shots-webview-backup"
$hadWebview = Test-Path $webviewDir
if ($hadWebview) {
  if (Test-Path $webviewBackup) { Remove-Item -Recurse -Force $webviewBackup }
  Copy-Item -Recurse -Force $webviewDir $webviewBackup -ErrorAction SilentlyContinue
}

Add-Type -AssemblyName System.Drawing
if (-not ("MsdShot" -as [type])) {
  Add-Type -Name MsdShot -Namespace "" -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool GetWindowRect(System.IntPtr h, out RECT r);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool PrintWindow(System.IntPtr h, System.IntPtr hdc, uint flags);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern uint GetDpiForWindow(System.IntPtr h);
public delegate bool EnumProc(System.IntPtr h, System.IntPtr l);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool EnumChildWindows(System.IntPtr parent, EnumProc cb, System.IntPtr l);
[System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)] public static extern System.IntPtr SendMessage(System.IntPtr h, uint msg, System.IntPtr w, System.Text.StringBuilder s);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);
public struct RECT { public int Left, Top, Right, Bottom; }
public static string FindVisibleChildText(System.IntPtr parent, string pattern) {
  string found = null;
  var re = new System.Text.RegularExpressions.Regex(pattern);
  EnumChildWindows(parent, (h, l) => {
    var sb = new System.Text.StringBuilder(512);
    SendMessage(h, 0x000D, (System.IntPtr)512, sb); // WM_GETTEXT also reads controls of another process
    if (IsWindowVisible(h) && re.IsMatch(sb.ToString())) { found = sb.ToString(); return false; }
    return true;
  }, System.IntPtr.Zero);
  return found;
}
"@
}
[MsdShot]::SetProcessDPIAware() | Out-Null

function Save-Window([IntPtr]$Handle, [string]$Path) {
  $r = New-Object MsdShot+RECT
  [MsdShot]::GetWindowRect($Handle, [ref]$r) | Out-Null
  $w = $r.Right - $r.Left; $h = $r.Bottom - $r.Top
  if ($w -le 0 -or $h -le 0) { return $false }
  $bmp = New-Object System.Drawing.Bitmap $w, $h
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $hdc = $g.GetHdc()
  [MsdShot]::PrintWindow($Handle, $hdc, 2) | Out-Null # PW_RENDERFULLCONTENT
  $g.ReleaseHdc($hdc)
  $bmp.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
  $g.Dispose(); $bmp.Dispose()
  return $true
}

# Waits until a visible control under the window shows text matching the pattern, so the page is
# drawn before it is captured (a busy PC can take seconds to build the inner dialog).
function Wait-Control([IntPtr]$Handle, [string]$Pattern, [int]$Seconds = 20) {
  $deadline = (Get-Date).AddSeconds($Seconds)
  while ((Get-Date) -lt $deadline) {
    $text = [MsdShot]::FindVisibleChildText($Handle, $Pattern)
    if ($text) { Start-Sleep -Milliseconds 800; return $text }
    Start-Sleep -Milliseconds 300
  }
  return $null
}

# Waits for a visible window of a process whose image name matches, returns the process.
function Wait-Window([scriptblock]$Match, [int]$Seconds = 30) {
  $deadline = (Get-Date).AddSeconds($Seconds)
  while ((Get-Date) -lt $deadline) {
    $p = Get-Process -ErrorAction SilentlyContinue | Where-Object $Match | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
    if ($p) { return $p }
    Start-Sleep -Milliseconds 300
  }
  return $null
}

$failed = 0
$shots = @()
try {
  # Installer licence page (Windows display language)
  $setup = Start-Process -FilePath $Installer -ArgumentList @("/D=$InstallDir") -PassThru
  $win = Wait-Window { $_.Id -eq $setup.Id }
  if ($win) {
    # the licence text control holds the EULA's first line
    if (-not (Wait-Control $win.MainWindowHandle "Required Notice")) { Write-Host "licence text did not appear"; $failed++ }
    $dpi = [MsdShot]::GetDpiForWindow($win.MainWindowHandle)
    $file = Join-Path $OutDir ("installer-licence-ui{0}-{1}dpi.png" -f (Get-UICulture).LCID, $dpi)
    if (Save-Window $win.MainWindowHandle $file) { $shots += $file } else { $failed++ }
  } else { Write-Host "installer window did not appear"; $failed++ }
  if (-not $setup.HasExited) { Stop-Process -Id $setup.Id -Force; $null = $setup.WaitForExit(5000) }
  if (Test-Path "$InstallDir\uninstall.exe") { throw "the installer copied files although it was closed on the licence page" }

  # Uninstaller confirm page with the data checkbox, once per language
  $p = Start-Process -FilePath $Installer -ArgumentList @("/S", "/NS", "/D=$InstallDir") -Wait -PassThru
  if ($p.ExitCode -ne 0) { throw "silent install failed with exit $($p.ExitCode)" }
  foreach ($lcid in $UninstallerLanguages) {
    Set-ItemProperty $LangKey -Name "Installer Language" -Value "$lcid"
    $before = @(Get-Process -ErrorAction SilentlyContinue | ForEach-Object Id)
    $u = Start-Uninstaller
    # The NSIS uninstaller copies itself to %TEMP%\~nsuN.tmp\Un.exe and runs from there.
    $win = Wait-Window { ($before -notcontains $_.Id) -and ($_.ProcessName -match '^(Un|Un_\w+|Au_|uninstall)$') }
    if ($win) {
      # the data checkbox ends with its size, for example "(1.5 GB)" or "(1 MB)"
      $box = Wait-Control $win.MainWindowHandle "\(\d+([.,]\d)? [MG]B\)$"
      if ($box) { Write-Host "checkbox: $box" } else { Write-Host "data checkbox did not appear for $lcid"; $failed++ }
      $dpi = [MsdShot]::GetDpiForWindow($win.MainWindowHandle)
      $file = Join-Path $OutDir ("uninstaller-confirm-{0}-{1}dpi.png" -f $LangNames[$lcid], $dpi)
      if (Save-Window $win.MainWindowHandle $file) { $shots += $file } else { $failed++ }
      Stop-Process -Id $win.Id -Force
    } else { Write-Host "uninstaller window did not appear for $lcid"; $failed++ }
    if (-not $u.HasExited) { Stop-Process -Id $u.Id -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Seconds 1
  }
}
finally {
  if (Test-Path "$InstallDir\uninstall.exe") {
    $null = Start-Uninstaller @("/S") -Wait
    $deadline = (Get-Date).AddSeconds(60)
    while ((Test-Path "$InstallDir\uninstall.exe") -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
  }
  foreach ($d in $DataRoot, $FakeProfile) { if (Test-Path $d) { Remove-Item -Recurse -Force $d } }
  if ($hadWebview -and (Test-Path $webviewBackup)) {
    New-Item -ItemType Directory -Force $webviewDir | Out-Null
    Copy-Item -Recurse -Force (Join-Path $webviewBackup "*") $webviewDir -ErrorAction SilentlyContinue
  }
  Remove-Item Env:MSD_DATA_ROOT -ErrorAction SilentlyContinue
}
$shots | ForEach-Object { Write-Host "screenshot: $_" }
if ($failed -gt 0) { exit 1 }
