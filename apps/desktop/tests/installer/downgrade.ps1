# Downgrade N to N-1 (R3-M8, ULTRAPLAN 9.1 "downgrade").
#   pwsh -NoProfile -File tests/installer/downgrade.ps1 -Older <N-1 setup.exe> -Newer <N setup.exe> [-Root ...]
# Installs N, adds a transcript, quits, then runs the N-1 installer silently over it.
# tauri.conf.json leaves bundle.windows.allowDowngrades at its default (true), so a silent
# downgrade must finish: version N-1 recorded, the data folder kept, and the older app must start
# on the library that N wrote (or refuse it with a message, never lose it). With allowDowngrades
# false the installer must refuse instead and leave N in place; the script reads the setting and
# checks whichever behaviour is configured.
# Exit code 1 when a check fails.
param(
  [Parameter(Mandatory)] [string]$Older,
  [Parameter(Mandatory)] [string]$Newer,
  [string]$Root = "D:\msd-tmp\installer-tests",
  [int]$DebugPort = 9473
)
. (Join-Path $PSScriptRoot "common.ps1")
$Older = (Resolve-Path $Older).Path
$Newer = (Resolve-Path $Newer).Path
$olderVersion = Get-InstallerVersion $Older
$newerVersion = Get-InstallerVersion $Newer
$conf = Get-Content (Join-Path $script:Desktop "src-tauri\tauri.conf.json") -Raw | ConvertFrom-Json
$allow = if ($null -ne $conf.bundle.windows.allowDowngrades) { [bool]$conf.bundle.windows.allowDowngrades } else { $true }
$ctx = New-InstallerTest -Name "downgrade" -Root $Root -DebugPort $DebugPort
try {
  Assert-CleanMachine $ctx
  Note "N $newerVersion -> N-1 $olderVersion; allowDowngrades $allow"
  Check "install N exits 0" ((Install-Silent $ctx $Newer) -eq 0)
  $app = Start-InstalledApp $ctx
  Check "N answers" (Wait-AppReady $ctx 180)
  Invoke-AppCommand $ctx "settings_set" @{ onboarded = $true } | Out-Null
  $paste = Invoke-AppCommand $ctx "import_paste" @{ text = "[00:03] Speaker 1: The downgrade check keeps 17 sheep."; title = "Downgrade check" }
  Check "N adds a transcript" ($paste.ok)
  Check "N quits" (Stop-InstalledApp $ctx)
  $newState = Get-InstalledState $ctx
  $sourcesBefore = @(Get-ChildItem (Join-Path $ctx.DataRoot "sources") -Filter *.json -ErrorAction SilentlyContinue).Count

  $code = Install-Silent $ctx $Older
  $state = Get-InstalledState $ctx
  if ($allow) {
    Check "silent downgrade exits 0" ($code -eq 0) "exit $code"
    Check "the uninstall entry now says N-1" ($state.DisplayVersion -eq $olderVersion) "$($state.DisplayVersion)"
    Check "HKCU Version now says N-1" ($state.Version -eq $olderVersion) "$($state.Version)"
    # CI builds both versions from one commit: the app is the same file and only the bridge differs
    # (built at another opt-level), so the bridge shows whether N-1's files replaced N's.
    Check "the N-1 binaries are installed" ($state.AppHash -and $state.BridgeHash -and $state.BridgeHash -ne $newState.BridgeHash) "bridge $($state.BridgeHash.Substring(0,12)) (was $($newState.BridgeHash.Substring(0,12))), app $($state.AppHash.Substring(0,12))"
  } else {
    Check "silent downgrade is refused" ($code -ne 0) "exit $code"
    Check "N stays installed" ($state.DisplayVersion -eq $newerVersion -and $state.AppHash -eq $newState.AppHash -and $state.BridgeHash -eq $newState.BridgeHash)
  }
  Check "the data folder and its transcripts are kept" ((Test-Path (Join-Path $ctx.DataRoot $script:Marker)) -and @(Get-ChildItem (Join-Path $ctx.DataRoot "sources") -Filter *.json -ErrorAction SilentlyContinue).Count -eq $sourcesBefore)

  $app = Start-InstalledApp $ctx
  $ready = Wait-AppReady $ctx 180
  Check "the installed app starts after the downgrade" $ready
  if ($ready) {
    $list = Invoke-AppCommand $ctx "transcript_list" @{}
    $titles = @($list.value | ForEach-Object { $_.title })
    if ($list.ok -and $titles -contains "Downgrade check") {
      Check "the older app reads the library N wrote" $true
    } else {
      # Acceptable only as a clear refusal; the library must still be on disk.
      $repair = Invoke-AppCommand $ctx "repair_verify" @{}
      Check "the older app reads the library N wrote, or refuses it without losing it" ((-not $list.ok) -and @(Get-ChildItem (Join-Path $ctx.DataRoot "sources") -Filter *.json).Count -eq $sourcesBefore) "list: $($list | ConvertTo-Json -Compress -Depth 3); repair: $($repair | ConvertTo-Json -Compress -Depth 3)"
    }
  }
  Check "the app quits" (Stop-InstalledApp $ctx)

  # Back up to N (the normal path afterwards).
  Check "upgrading back to N exits 0" ((Install-Silent $ctx $Newer) -eq 0)
  Check "N is recorded again" ((Get-InstalledState $ctx).DisplayVersion -eq $newerVersion)
} catch {
  Check "test ran to the end" $false $_.Exception.Message
}
exit (Complete-InstallerTest $ctx)
