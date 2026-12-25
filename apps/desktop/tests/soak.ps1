# Soak run for MuteScroll Desktop (ULTRAPLAN Phase 10: 72 h before the public launch; R3-M8).
#   pwsh -NoProfile -File tests/soak.ps1 -App <MuteScrollDesktop.exe> [-Hours 72 | -Minutes 30]
#        [-Runtime real|fake|none] [-FakeServer <exe> -Launcher <exe>] [-Work <dir>] [-Out <dir>]
#        [-SampleSeconds 60] [-AskSeconds 300] [-CdpPort 9461]
#
# Starts the app in a fake profile (tests/e2e-native/start-app.mjs: copy of the app, test data
# root, runtime layout, fixtures imported), then every -SampleSeconds records, for the app and
# for every llama-server it runs (and the app's WebView2 processes):
#   working set and private bytes (MB), handles and threads;
# the page's responsiveness (one IPC round trip and the time to paint two frames,
# tests/soak-probe.mjs ping) and, every -AskSeconds, one answer (first token and done, ms).
# At the end it quits the app, writes samples.csv and summary.json to -Out, and prints the trend
# per hour (least-squares slope over the second half, so the warm-up does not count) with these
# limits: app private bytes <= 30 MB/h, llama-server private bytes <= 30 MB/h, handles <= 200/h,
# threads <= 10/h, answer time not more than 50% slower at the end than at the start.
# Real runs need the GPU and the real models (run one at a time) and MSD_E2E_COMPONENTS pointing
# at the components folder that holds them. Exit code 1 when a limit fails.
param(
  [Parameter(Mandatory)] [string]$App,
  [double]$Hours = 0,
  [double]$Minutes = 30,
  [ValidateSet("real", "fake", "none")] [string]$Runtime = "real",
  [string]$FakeServer = "",
  [string]$Launcher = "",
  [string]$Work = "D:\msd-tmp\soak\work",
  [string]$Out = "D:\msd-tmp\soak",
  [int]$SampleSeconds = 60,
  [int]$AskSeconds = 300,
  [int]$CdpPort = 9461,
  [string]$Question = "What fee do they talk about, and how much did costs go up?"
)
$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$desktop = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$duration = if ($Hours -gt 0) { [TimeSpan]::FromHours($Hours) } else { [TimeSpan]::FromMinutes($Minutes) }
New-Item -ItemType Directory -Force $Out | Out-Null
$csv = Join-Path $Out "samples.csv"
$summaryFile = Join-Path $Out "summary.json"
$env:MSD_E2E_OUT = Join-Path $Out "e2e-out"
$env:MSD_E2E_CDP_PORT = "$CdpPort"

$startArgs = @((Join-Path $desktop "tests\e2e-native\start-app.mjs"), "--app", (Resolve-Path $App).Path, "--work", $Work, "--runtime", $Runtime, "--cdp-port", "$CdpPort")
if ($FakeServer) { $startArgs += @("--fake-server", $FakeServer) }
if ($Launcher) { $startArgs += @("--launcher", $Launcher) }
$ready = node @startArgs 2>&1 | ForEach-Object { "$_" } | Where-Object { $_.StartsWith("READY ") } | Select-Object -Last 1
if (-not $ready) { throw "start-app.mjs did not report READY" }
$run = $ready.Substring(6) | ConvertFrom-Json
$appPid = [int]$run.pid
Write-Host "soak: app $appPid, runtime $Runtime ($($run.layout)), imported $($run.imported -join ','), for $($duration.TotalMinutes) min"

function Get-Tree {
  # The app, its llama-server children and its WebView2 processes (command line names our profile).
  $all = Get-CimInstance Win32_Process -Filter "Name='MuteScrollDesktop.exe' OR Name='llama-server.exe' OR Name='msd-fake-llama-server.exe' OR Name='msedgewebview2.exe'"
  $appProc = $all | Where-Object { $_.ProcessId -eq $appPid }
  $llama = $all | Where-Object { ($_.Name -eq "llama-server.exe" -or $_.Name -eq "msd-fake-llama-server.exe") -and $_.ExecutablePath -and ($_.ExecutablePath.StartsWith($run.work, [StringComparison]::OrdinalIgnoreCase) -or $_.ParentProcessId -eq $appPid) }
  $web = $all | Where-Object { $_.Name -eq "msedgewebview2.exe" -and $_.CommandLine -like "*$($run.work)*" }
  [pscustomobject]@{ App = $appProc; Llama = @($llama); Web = @($web) }
}
function Measure-Procs($cims) {
  $procs = @($cims | ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue })
  [pscustomobject]@{
    Count = $procs.Count
    WsMb = [math]::Round((($procs | Measure-Object WorkingSet64 -Sum).Sum) / 1MB, 1)
    PrivMb = [math]::Round((($procs | Measure-Object PrivateMemorySize64 -Sum).Sum) / 1MB, 1)
    Handles = [int](($procs | Measure-Object HandleCount -Sum).Sum)
    Threads = [int](($procs | ForEach-Object { $_.Threads.Count } | Measure-Object -Sum).Sum)
  }
}
function Invoke-Probe([string[]]$ProbeArgs) {
  $line = node (Join-Path $desktop "tests\soak-probe.mjs") @ProbeArgs 2>&1 | ForEach-Object { "$_" } | Where-Object { $_.StartsWith("{") } | Select-Object -Last 1
  try { return ($line | ConvertFrom-Json) } catch { return [pscustomobject]@{ error = "$line" } }
}

"time,minutes,app_alive,app_ws_mb,app_priv_mb,app_handles,app_threads,llama_count,llama_ws_mb,llama_priv_mb,llama_handles,llama_threads,web_count,web_ws_mb,ipc_ms,frame_ms,dom_nodes,heap_mb,ask_status,ask_first_ms,ask_done_ms" | Set-Content -Encoding utf8 $csv
$t0 = Get-Date
$lastAsk = [datetime]::MinValue
$samples = New-Object System.Collections.Generic.List[object]
while (((Get-Date) - $t0) -lt $duration) {
  $tick = Get-Date
  $tree = Get-Tree
  $alive = [bool]$tree.App
  $a = Measure-Procs @($tree.App)
  $l = Measure-Procs $tree.Llama
  $w = Measure-Procs $tree.Web
  $ping = if ($alive) { Invoke-Probe @("ping") } else { [pscustomobject]@{ error = "app gone" } }
  $ask = $null
  if ($alive -and $Runtime -ne "none" -and ((Get-Date) - $lastAsk).TotalSeconds -ge $AskSeconds) {
    $ask = Invoke-Probe @("ask", $Question, "300")
    $lastAsk = Get-Date
  }
  $row = [pscustomobject]@{
    time = $tick.ToString("o"); minutes = [math]::Round(($tick - $t0).TotalMinutes, 2); app_alive = $alive
    app_ws_mb = $a.WsMb; app_priv_mb = $a.PrivMb; app_handles = $a.Handles; app_threads = $a.Threads
    llama_count = $l.Count; llama_ws_mb = $l.WsMb; llama_priv_mb = $l.PrivMb; llama_handles = $l.Handles; llama_threads = $l.Threads
    web_count = $w.Count; web_ws_mb = $w.WsMb
    ipc_ms = $ping.ipc_ms; frame_ms = $ping.frame_ms; dom_nodes = $ping.dom_nodes; heap_mb = $ping.heap_mb
    ask_status = $ask.status; ask_first_ms = $ask.first_ms; ask_done_ms = $ask.done_ms
  }
  $samples.Add($row)
  ($row.PSObject.Properties | ForEach-Object { $v = $_.Value; if ($null -eq $v) { "" } else { "$v" } }) -join "," | Add-Content -Encoding utf8 $csv
  Write-Host ("{0,6:n1} min  app {1} MB priv, {2} handles, {3} threads | llama x{4} {5} MB priv, {6} handles | ipc {7} ms, frame {8} ms{9}" -f $row.minutes, $a.PrivMb, $a.Handles, $a.Threads, $l.Count, $l.PrivMb, $l.Handles, $ping.ipc_ms, $ping.frame_ms, $(if ($ask) { " | ask $($ask.status) first $($ask.first_ms) ms done $($ask.done_ms) ms" } else { "" }))
  if (-not $alive) { Write-Host "soak: the app is gone"; break }
  $sleep = $SampleSeconds - ((Get-Date) - $tick).TotalSeconds
  if ($sleep -gt 0) { Start-Sleep -Seconds ([int][math]::Ceiling($sleep)) }
}

# Quit the app with the run's environment, then check nothing is left.
$saved = @{}
foreach ($p in $run.env.PSObject.Properties) { $saved[$p.Name] = [Environment]::GetEnvironmentVariable($p.Name); [Environment]::SetEnvironmentVariable($p.Name, "$($p.Value)") }
try { Start-Process -FilePath $run.app -ArgumentList "--quit-running" -Wait | Out-Null } finally { foreach ($k in $saved.Keys) { [Environment]::SetEnvironmentVariable($k, $saved[$k]) } }
$deadline = (Get-Date).AddSeconds(45)
while ((Get-Process -Id $appPid -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 1 }
$quit = -not (Get-Process -Id $appPid -ErrorAction SilentlyContinue)
Start-Sleep -Seconds 5
$leftLlama = (Get-Tree).Llama.Count

function Get-Slope($rows, [string]$field) {
  # Least squares over the second half of the run, per hour.
  $pts = @($rows | Where-Object { $null -ne $_.$field -and "$($_.$field)" -ne "" } | ForEach-Object { [pscustomobject]@{ x = [double]$_.minutes / 60; y = [double]$_.$field } })
  $half = @($pts | Select-Object -Skip ([math]::Floor($pts.Count / 2)))
  if ($half.Count -lt 3) { return $null }
  $mx = ($half | Measure-Object x -Average).Average; $my = ($half | Measure-Object y -Average).Average
  $num = ($half | ForEach-Object { ($_.x - $mx) * ($_.y - $my) } | Measure-Object -Sum).Sum
  $den = ($half | ForEach-Object { ($_.x - $mx) * ($_.x - $mx) } | Measure-Object -Sum).Sum
  if ($den -eq 0) { return $null }
  return [math]::Round($num / $den, 2)
}
$asks = @($samples | Where-Object { $_.ask_done_ms })
$third = [math]::Max(1, [math]::Floor($asks.Count / 3))
$askStart = if ($asks.Count) { ($asks | Select-Object -First $third | Measure-Object ask_done_ms -Average).Average } else { $null }
$askEnd = if ($asks.Count) { ($asks | Select-Object -Last $third | Measure-Object ask_done_ms -Average).Average } else { $null }
$limits = [ordered]@{ app_priv_mb = 30; llama_priv_mb = 30; app_handles = 200; llama_handles = 200; app_threads = 10; llama_threads = 10 }
$trend = [ordered]@{}
foreach ($f in "app_ws_mb", "app_priv_mb", "app_handles", "app_threads", "llama_ws_mb", "llama_priv_mb", "llama_handles", "llama_threads", "web_ws_mb", "ipc_ms", "frame_ms", "heap_mb", "dom_nodes") { $trend[$f] = Get-Slope $samples $f }
$failures = New-Object System.Collections.Generic.List[string]
foreach ($k in $limits.Keys) { if ($null -ne $trend[$k] -and $trend[$k] -gt $limits[$k]) { $failures.Add("$k grows $($trend[$k])/h (limit $($limits[$k])/h)") } }
if ($askStart -and $askEnd -and $askEnd -gt 1.5 * $askStart) { $failures.Add("answers got slower: $([int]$askStart) ms -> $([int]$askEnd) ms") }
if (@($samples | Where-Object { -not $_.app_alive }).Count) { $failures.Add("the app exited during the soak") }
$badAsks = @($samples | Where-Object { $_.ask_status -and $_.ask_status -ne "answered" })
if ($badAsks.Count) { $failures.Add("$($badAsks.Count) of $(@($samples | Where-Object { $_.ask_status }).Count) answers did not finish as answered: $(($badAsks | ForEach-Object ask_status | Select-Object -Unique) -join ', ')") }
if (-not $quit) { $failures.Add("the app did not quit with --quit-running") }
if ($leftLlama) { $failures.Add("$leftLlama llama-server processes left after quit") }
$first = $samples | Select-Object -First 1
$last = $samples | Select-Object -Last 1
$summary = [ordered]@{
  runtime = $Runtime; minutes = [math]::Round(((Get-Date) - $t0).TotalMinutes, 1); samples = $samples.Count; asks = $asks.Count
  first = $first; last = $last; slope_per_hour_second_half = $trend
  ask_done_ms_first_third = $askStart; ask_done_ms_last_third = $askEnd
  quit = $quit; llama_left = $leftLlama; failures = $failures
}
$summary | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 $summaryFile
Write-Host "soak summary ($($summary.minutes) min, $($samples.Count) samples, $($asks.Count) answers): $summaryFile"
foreach ($k in $trend.Keys) { Write-Host ("  {0,-14} {1,8} per hour   first {2}  last {3}" -f $k, $trend[$k], $first.$k, $last.$k) }
Write-Host ("  answer done   first third {0} ms, last third {1} ms" -f [int]$askStart, [int]$askEnd)
foreach ($f in $failures) { Write-Host "FAIL $f" }
if (-not $failures.Count) { Write-Host "soak: ok" }
exit ($(if ($failures.Count) { 1 } else { 0 }))
