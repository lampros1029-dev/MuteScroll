# Upgrade N-1 to N while an assistant holds the bridge (R3-M8, ULTRAPLAN 5.2 and 9.1).
#   pwsh -NoProfile -File tests/installer/upgrade-locked.ps1 -Older <N-1 setup.exe> -Newer <N setup.exe> [-Root ...]
# 1. install N-1 and start it; an "assistant" (hold-bridge.mjs) runs DATA_ROOT\bin's bridge and
#    lists tools every 2 s on one session;
# 2. run the N installer silently while both run: it closes the app, must not end or replace the
#    held bridge, and records N;
# 3. start N: it swaps the bridge by rename (the running copy moves to bin\old), the held session
#    keeps working against the new app without a new initialize, and a fresh bridge passes
#    --self-test;
# 4. after the assistant quits, the next start clears bin\old.
# The two installers must carry different bridges (tests/installer/build-versions.ps1 builds them
# from two builds). Exit code 1 when a check fails.
param(
  [Parameter(Mandatory)] [string]$Older,
  [Parameter(Mandatory)] [string]$Newer,
  [string]$Root = "D:\msd-tmp\installer-tests",
  [int]$DebugPort = 9474
)
. (Join-Path $PSScriptRoot "common.ps1")
$Older = (Resolve-Path $Older).Path
$Newer = (Resolve-Path $Newer).Path
$olderVersion = Get-InstallerVersion $Older
$newerVersion = Get-InstallerVersion $Newer
$ctx = New-InstallerTest -Name "upgrade-locked" -Root $Root -DebugPort $DebugPort
$log = Join-Path $ctx.Base "hold-bridge.jsonl"
$stop = Join-Path $ctx.Base "hold-bridge.stop"
$holder = $null

function Read-HoldLog { if (Test-Path $log) { @(Get-Content $log | ForEach-Object { $_ | ConvertFrom-Json }) } else { @() } }
function Wait-HoldOk([int]$After, [int]$Seconds) {
  $deadline = (Get-Date).AddSeconds($Seconds)
  while ((Get-Date) -lt $deadline) {
    $rows = Read-HoldLog
    if (@($rows | Select-Object -Skip $After | Where-Object { $_.ok -eq $true }).Count -ge 2) { return $true }
    Start-Sleep -Seconds 1
  }
  return $false
}

try {
  Assert-CleanMachine $ctx
  Note "N-1 $olderVersion ($Older) -> N $newerVersion ($Newer)"
  Check "1. install N-1 exits 0" ((Install-Silent $ctx $Older) -eq 0)
  $binBridge = Join-Path $ctx.DataRoot "bin\mutescroll-desktop-mcp.exe"
  $oldHash = (Get-FileHash $binBridge).Hash
  $app = Start-InstalledApp $ctx
  Check "1. N-1 answers" (Wait-AppReady $ctx 180)
  Invoke-AppCommand $ctx "settings_set" @{ onboarded = $true } | Out-Null

  Remove-Item $log, $stop -ErrorAction SilentlyContinue
  $holdScript = Join-Path $PSScriptRoot "hold-bridge.mjs"
  # The bridge starts the app itself (`--headless`) when the pipe goes away: give it the test's
  # WebView2 folder and debugging port too, so an app it starts can be probed like ours.
  $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $ctx.FakeHome "WebView2"
  $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$($ctx.DebugPort)"
  try {
    $holder = Invoke-WithFakeProfile $ctx { Start-Process -FilePath (Get-Command node).Source -ArgumentList @("`"$holdScript`"", "`"$binBridge`"", "`"$log`"", "`"$stop`"") -PassThru -WindowStyle Hidden }
  } finally {
    Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER, Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -ErrorAction SilentlyContinue
  }
  Check "1. the assistant's session lists tools through DATA_ROOT\bin's bridge" (Wait-HoldOk 0 60) "$((Read-HoldLog | Select-Object -Last 1) | ConvertTo-Json -Compress)"
  $bridgeProc = @(Get-Process mutescroll-desktop-mcp -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $binBridge })
  Check "1. that bridge runs from DATA_ROOT\bin" ($bridgeProc.Count -eq 1) "$($bridgeProc.Id)"
  $locked = $false
  try { [IO.File]::Open($binBridge, "Open", "ReadWrite", "None").Dispose() } catch { $locked = $true }
  Check "1. and its file is locked while it runs" $locked

  $rowsBefore = (Read-HoldLog).Count
  $sw = [Diagnostics.Stopwatch]::StartNew()
  # Run the installer and watch for app processes started meanwhile: the held bridge starts the
  # app (`--headless`) when its pipe goes away, and a copy started from the install folder during
  # the install can lock its files.
  $installArgs = @("/S", "/NS", "/D=$($ctx.InstallDir)")
  $inst = Invoke-WithFakeProfile $ctx { Start-Process -FilePath $Newer -ArgumentList $installArgs -PassThru }
  $relaunched = @{}
  while (-not $inst.HasExited) {
    Get-CimInstance Win32_Process -Filter "Name='MuteScrollDesktop.exe'" | Where-Object { $_.ProcessId -ne $app.Id -and $_.ParentProcessId -eq $bridgeProc.Id } | ForEach-Object {
      if (-not $relaunched.ContainsKey($_.ProcessId)) { $relaunched[$_.ProcessId] = "{0:n1} s: pid {1} {2}" -f $sw.Elapsed.TotalSeconds, $_.ProcessId, $_.CommandLine }
    }
    Start-Sleep -Milliseconds 200
  }
  $inst.WaitForExit()
  $code = $inst.ExitCode
  Check "2. the held bridge does not start the app again while the installer runs" ($relaunched.Count -eq 0) (($relaunched.Values | Sort-Object) -join "; ")
  Check "2. the N installer exits 0 while the app runs and the bridge is held" ($code -eq 0) "exit $code, $([int]$sw.Elapsed.TotalSeconds) s"
  # A copy the bridge started may still run the N-1 binary: let it go before checking N.
  foreach ($procId in $relaunched.Keys) { Stop-Process -Id $procId -ErrorAction SilentlyContinue }
  $state = Get-InstalledState $ctx
  Check "2. N is recorded" ($state.DisplayVersion -eq $newerVersion -and $state.Version -eq $newerVersion) "$($state.DisplayVersion) / $($state.Version)"
  Check "2. the app was closed for the upgrade" (-not (Get-Process -Id $app.Id -ErrorAction SilentlyContinue))
  $stillRunning = @(Get-Process -Id $bridgeProc.Id -ErrorAction SilentlyContinue).Count -eq 1
  Check "2. the installer did not end the held bridge" $stillRunning
  # Once the installer is done the held bridge may start N by itself, and N then swaps the bridge
  # before this line runs. N renames the running copy into bin\old; an installer that wrote over
  # the file would leave no N-1 copy there, so that is what tells the two apart.
  $binNow = (Get-FileHash $binBridge).Hash
  $renamed = @(Get-ChildItem (Join-Path $ctx.DataRoot "bin\old") -Filter "*.old" -ErrorAction SilentlyContinue | Where-Object { (Get-FileHash $_.FullName).Hash -eq $oldHash }).Count -ge 1
  Check "2. nor replace it in DATA_ROOT\bin" ($binNow -eq $oldHash -or $renamed) $(if ($binNow -eq $oldHash) { "still N-1" } elseif ($renamed) { "N, started by the held bridge, already swapped it by rename" } else { "overwritten: no N-1 copy in bin\old" })
  Check "2. the N bridge differs from N-1 (else the swap cannot be tested)" ($state.BridgeHash -ne $oldHash) "N $($state.BridgeHash.Substring(0,12)), N-1 $($oldHash.Substring(0,12))"

  # The held bridge may already have started N headless; then this start opens its window.
  $app = Start-InstalledApp $ctx
  Check "3. N answers" (Wait-AppReady $ctx 180)
  $running = @(Get-CimInstance Win32_Process -Filter "Name='MuteScrollDesktop.exe'" | Where-Object { $_.ExecutablePath -like "$($ctx.InstallDir)*" })
  Note "3. N app processes: $(($running | ForEach-Object { "$($_.ProcessId) parent $($_.ParentProcessId) $($_.CommandLine -replace '^.*MuteScrollDesktop\.exe"?', '')" }) -join '; ')"
  $deadline = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $deadline -and (Get-FileHash $binBridge).Hash -ne $state.BridgeHash) { Start-Sleep -Seconds 1 }
  Check "3. N swapped its bridge into DATA_ROOT\bin" ((Get-FileHash $binBridge).Hash -eq $state.BridgeHash)
  $old = @(Get-ChildItem (Join-Path $ctx.DataRoot "bin\old") -Filter "*.old" -ErrorAction SilentlyContinue)
  Check "3. the running N-1 copy moved to bin\old and keeps running" ((@($old | Where-Object { (Get-FileHash $_.FullName).Hash -eq $oldHash }).Count -ge 1) -and [bool](Get-Process -Id $bridgeProc.Id -ErrorAction SilentlyContinue)) "$($old.Name -join ', ')"
  $resumed = Wait-HoldOk $rowsBefore 90
  $rows = Read-HoldLog | Select-Object -Skip $rowsBefore
  $gap = @($rows | Where-Object { $_.ok -eq $false }).Count
  Check "3. the held session works again against N without a new initialize" $resumed "$gap failed calls while the app was down"
  $self = Invoke-WithFakeProfile $ctx { & $binBridge --self-test 2>&1 | Out-String }
  Check "3. a fresh bridge from DATA_ROOT\bin passes --self-test" ($LASTEXITCODE -eq 0) (($self -split "`n" | Where-Object { $_ -match "PASS|FAIL" }) -join "; ")

  New-Item -ItemType File -Force $stop | Out-Null
  $holder | Wait-Process -Timeout 30 -ErrorAction SilentlyContinue
  $done = Read-HoldLog | Where-Object { $_.done } | Select-Object -Last 1
  Check "4. the assistant's bridge exits 0 when it closes" ($done -and $done.exit -eq 0) "$($done | ConvertTo-Json -Compress)"
  Check "4. N quits" (Stop-InstalledApp $ctx)
  $app = Start-InstalledApp $ctx
  Check "4. N starts again" (Wait-AppReady $ctx 180)
  Start-Sleep -Seconds 3
  Check "4. the next start clears bin\old" (@(Get-ChildItem (Join-Path $ctx.DataRoot "bin\old") -File -ErrorAction SilentlyContinue).Count -eq 0)
  Check "4. N quits" (Stop-InstalledApp $ctx)
} catch {
  Check "test ran to the end" $false $_.Exception.Message
} finally {
  if ($holder -and -not $holder.HasExited) { New-Item -ItemType File -Force $stop | Out-Null; $holder | Wait-Process -Timeout 20 -ErrorAction SilentlyContinue; if (-not $holder.HasExited) { $holder.Kill() } }
}
exit (Complete-InstallerTest $ctx)
