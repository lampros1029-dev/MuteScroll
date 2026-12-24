# A second local Windows user (R3-M8, ULTRAPLAN 9.1). NEEDS A TEST VM with two standard accounts
# (operator, R3-B8). Refuses to run without -OnTestVm.
#   Account A:  pwsh -NoProfile -File tests/installer/second-user.ps1 -Installer <setup.exe> -OnTestVm -Step install-a
#   Account B:  pwsh -NoProfile -File tests/installer/second-user.ps1 -Installer <setup.exe> -OnTestVm -Step check-b
#   Account A:  pwsh -NoProfile -File tests/installer/second-user.ps1 -Installer <setup.exe> -OnTestVm -Step cleanup-a
#
# install-a: installs for A (real profile of the VM account, no fake profile: the point is two
#            real accounts), starts the app and leaves it running, writes A's SID and pipe name to
#            C:\Users\Public\msd-second-user.json.
# check-b:   in B's session while A's app runs: B has no install and no data folder of A's; B
#            installs for itself, B's app starts its own pipe (named with B's SID) and B's bridge
#            --self-test passes; B cannot open A's pipe (access denied, the pipe DACL is A only);
#            A's install folder is not writable for B; B uninstalls with /DELETEAPPDATA.
# cleanup-a: A's install and data are untouched by B; A uninstalls.
# Exit code 1 when a check fails.
param(
  [Parameter(Mandatory)] [string]$Installer,
  [switch]$OnTestVm,
  [Parameter(Mandatory)] [ValidateSet("install-a", "check-b", "cleanup-a")] [string]$Step
)
if (-not $OnTestVm) {
  Write-Host "second-user.ps1 needs a test VM with two Windows accounts (operator step, R3-B8)."
  Write-Host "Run it there with -OnTestVm. Nothing was changed on this PC."
  exit 2
}
$ErrorActionPreference = "Stop"
$results = New-Object System.Collections.Generic.List[string]
$failed = 0
function Check([string]$Name, [bool]$Ok, [string]$Detail = "") {
  $line = "{0} {1}{2}" -f ($(if ($Ok) { "PASS" } else { "FAIL" })), $Name, $(if ($Detail) { " ($Detail)" } else { "" })
  $script:results.Add($line); Write-Host $line
  if (-not $Ok) { $script:failed++ }
}
$shared = "C:\Users\Public\msd-second-user.json"
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$pipe = "\\.\pipe\mutescroll-library-$sid"
$installDir = Join-Path $env:LOCALAPPDATA "Programs\MuteScrollDesktop"
$dataRoot = Join-Path $env:LOCALAPPDATA "MuteScrollDesktop"
$Installer = (Resolve-Path $Installer).Path

function Test-PipeOpen([string]$Name) {
  $short = $Name -replace '^\\\\\.\\pipe\\', ''
  $client = New-Object System.IO.Pipes.NamedPipeClientStream(".", $short, [System.IO.Pipes.PipeDirection]::InOut)
  try { $client.Connect(3000); return "connected" } catch [UnauthorizedAccessException] { return "denied" } catch { return "error: $($_.Exception.GetType().Name)" } finally { $client.Dispose() }
}

switch ($Step) {
  "install-a" {
    $p = Start-Process -FilePath $Installer -ArgumentList @("/S", "/NS") -Wait -PassThru
    Check "A install exits 0" ($p.ExitCode -eq 0) "exit $($p.ExitCode)"
    Start-Process -FilePath "$installDir\MuteScrollDesktop.exe" | Out-Null
    Start-Sleep -Seconds 20
    Check "A's app is running" (@(Get-Process MuteScrollDesktop -ErrorAction SilentlyContinue).Count -ge 1)
    Check "A's pipe accepts A" ((Test-PipeOpen $pipe) -eq "connected")
    @{ sid = $sid; pipe = $pipe; installDir = $installDir; dataRoot = $dataRoot; appHash = (Get-FileHash "$installDir\MuteScrollDesktop.exe").Hash } | ConvertTo-Json | Set-Content -Encoding utf8 $shared
    Write-Host "Leave A's app running, sign in as B and run -Step check-b."
  }
  "check-b" {
    $a = Get-Content $shared -Raw | ConvertFrom-Json
    Check "this is a different account from A" ($sid -ne $a.sid)
    Check "B has no MuteScroll Desktop install before installing" (-not (Test-Path "HKCU:\Software\MuteScroll\Desktop") -and -not (Test-Path "$installDir\MuteScrollDesktop.exe"))
    Check "B cannot open A's pipe" ((Test-PipeOpen $a.pipe) -ne "connected") (Test-PipeOpen $a.pipe)
    $writable = $true
    try { [IO.File]::WriteAllText((Join-Path $a.installDir "b-was-here.txt"), "x") } catch { $writable = $false }
    Check "A's install folder is not writable for B" (-not $writable)
    $p = Start-Process -FilePath $Installer -ArgumentList @("/S", "/NS") -Wait -PassThru
    Check "B install exits 0 while A's app runs" ($p.ExitCode -eq 0) "exit $($p.ExitCode)"
    Start-Process -FilePath "$installDir\MuteScrollDesktop.exe" | Out-Null
    Start-Sleep -Seconds 20
    Check "B's app runs next to A's" (@(Get-Process MuteScrollDesktop -IncludeUserName -ErrorAction SilentlyContinue | Where-Object { $_.UserName -like "*$env:USERNAME" }).Count -ge 1)
    Check "B's own pipe accepts B" ((Test-PipeOpen $pipe) -eq "connected")
    $self = & (Join-Path $dataRoot "bin\mutescroll-desktop-mcp.exe") --self-test 2>&1 | Out-String
    Check "B's bridge --self-test passes" ($LASTEXITCODE -eq 0) (($self -split "`n" | Where-Object { $_ -match "PASS|FAIL" }) -join "; ")
    & "$installDir\MuteScrollDesktop.exe" --quit-running
    Start-Sleep -Seconds 10
    $p = Start-Process -FilePath "$installDir\uninstall.exe" -ArgumentList @("/S", "/DELETEAPPDATA") -Wait -PassThru
    Start-Sleep -Seconds 15
    Check "B uninstalls" (-not (Test-Path "$installDir\MuteScrollDesktop.exe"))
    Write-Host "Sign in as A and run -Step cleanup-a."
  }
  "cleanup-a" {
    $a = Get-Content $shared -Raw | ConvertFrom-Json
    Check "this is A" ($sid -eq $a.sid)
    Check "A's app is unchanged" ((Get-FileHash "$installDir\MuteScrollDesktop.exe").Hash -eq $a.appHash)
    Check "A's data folder is still there" (Test-Path $dataRoot)
    Check "B left no file in A's install folder" (-not (Test-Path (Join-Path $installDir "b-was-here.txt")))
    & "$installDir\MuteScrollDesktop.exe" --quit-running
    Start-Sleep -Seconds 10
    Start-Process -FilePath "$installDir\uninstall.exe" -ArgumentList @("/S", "/DELETEAPPDATA") -Wait | Out-Null
    Start-Sleep -Seconds 15
    Check "A uninstalls" (-not (Test-Path "$installDir\MuteScrollDesktop.exe"))
    Remove-Item $shared -ErrorAction SilentlyContinue
  }
}
Write-Host ("second-user {0}: {1} failed" -f $Step, $failed)
exit ($(if ($failed) { 1 } else { 0 }))
