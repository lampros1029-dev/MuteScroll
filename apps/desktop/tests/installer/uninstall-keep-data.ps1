# Uninstall that keeps the libraries, then reinstall and find them again (R3-M8, ULTRAPLAN 7.9).
#   pwsh -NoProfile -File tests/installer/uninstall-keep-data.ps1 -Installer <setup.exe> [-Root ...]
# 1. silent install, start the app (fake profile, test data root), paste a transcript through the
#    app's own IPC, quit;
# 2. silent uninstall without /DELETEAPPDATA: the app is gone, the data folder (catalog, sources,
#    marker) stays, and of the registry keys only the place of that folder;
# 3. silent install again, start the app, both without being told the folder: they find it, and
#    the transcript is still there and searchable;
# 4. silent uninstall with /DELETEAPPDATA: the data folder goes.
# Exit code 1 when a check fails.
param(
  [Parameter(Mandatory)] [string]$Installer,
  [string]$Root = "D:\msd-tmp\installer-tests",
  [int]$DebugPort = 9472
)
. (Join-Path $PSScriptRoot "common.ps1")
$Installer = (Resolve-Path $Installer).Path
$ctx = New-InstallerTest -Name "uninstall-keep-data" -Root $Root -DebugPort $DebugPort
$title = "Kept library check"
$phrase = "the anchovy budget stayed at 4,200 euros"
try {
  Assert-CleanMachine $ctx
  Check "1. install exits 0" ((Install-Silent $ctx $Installer) -eq 0)
  $app = Start-InstalledApp $ctx
  Check "1. installed app answers on its page" (Wait-AppReady $ctx 180)
  Invoke-AppCommand $ctx "settings_set" @{ onboarded = $true } | Out-Null
  $paste = Invoke-AppCommand $ctx "import_paste" @{ text = "[00:05] Speaker 1: Last week $phrase.`n[00:20] Speaker 2: Good."; title = $title }
  Check "1. a transcript is added through the app" ($paste.ok) ($paste | ConvertTo-Json -Compress -Depth 4).Substring(0, [Math]::Min(200, ($paste | ConvertTo-Json -Compress -Depth 4).Length))
  $found = Invoke-AppCommand $ctx "search_query" @{ query = "anchovy budget" }
  Check "1. it is searchable" ($found.ok -and @($found.value.results).Count -gt 0)
  Check "1. the app quits when asked" (Stop-InstalledApp $ctx)
  $sources = @(Get-ChildItem (Join-Path $ctx.DataRoot "sources") -Filter *.json -ErrorAction SilentlyContinue)
  Check "1. the transcript is saved in the data folder" ($sources.Count -ge 1) "$($sources.Count) source files"

  $code = Uninstall-Silent $ctx
  Check "2. uninstall (keep data) exits 0" ($code -eq 0) "exit $code"
  Check "2. the app is gone" (-not (Test-Path "$($ctx.InstallDir)\MuteScrollDesktop.exe"))
  Check "2. the uninstall entry is gone" (-not (Test-Path $script:UninstKey))
  Check "2. of our HKCU key only the folder with the kept data stays" (Test-OnlyDataRootLeft $ctx)
  Check "2. data folder, marker and sources stay" ((Test-Path (Join-Path $ctx.DataRoot $script:Marker)) -and @(Get-ChildItem (Join-Path $ctx.DataRoot "sources") -Filter *.json -ErrorAction SilentlyContinue).Count -eq $sources.Count)

  # As on a user's PC: only the registry knows where the data is.
  Remove-Item Env:MSD_DATA_ROOT
  Check "3. reinstall exits 0" ((Install-Silent $ctx $Installer) -eq 0)
  Check "3. the reinstall records the same data folder" ((Get-InstalledState $ctx).DataRoot -eq $ctx.DataRoot)
  $app = Start-InstalledApp $ctx
  Check "3. the reinstalled app answers" (Wait-AppReady $ctx 180)
  $list = Invoke-AppCommand $ctx "transcript_list" @{}
  $titles = @($list.value | ForEach-Object { $_.title })
  Check "3. the kept transcript is listed" ($titles -contains $title) ($titles -join ", ")
  $again = Invoke-AppCommand $ctx "search_query" @{ query = "anchovy budget" }
  Check "3. and still found by search" ($again.ok -and @($again.value.results | Where-Object { $_.text -like "*anchovy*" }).Count -gt 0)
  Check "3. the app quits when asked" (Stop-InstalledApp $ctx)
  $env:MSD_DATA_ROOT = $ctx.DataRoot

  $code = Uninstall-Silent $ctx @("/DELETEAPPDATA")
  Check "4. uninstall with /DELETEAPPDATA exits 0" ($code -eq 0) "exit $code"
  Check "4. the data folder is removed" (-not (Test-Path $ctx.DataRoot))
  Check "4. our HKCU key is gone" (-not (Test-Path $script:MsdKey))
} catch {
  Check "test ran to the end" $false $_.Exception.Message
}
exit (Complete-InstallerTest $ctx)
