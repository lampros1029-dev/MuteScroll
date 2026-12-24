# Reads and photographs the app's native message dialog (test harness only, never the app): finds
# the #32770 window of process -AppPid, brings it above other windows without taking focus,
# saves a picture of that window only (-Out, PNG; nothing else on the desktop is captured) and
# prints its title and texts as JSON, read through UI Automation.
#   powershell -NoProfile -File tools/dialog-shot.ps1 -AppPid 1234 -Out <file.png>
param(
  [Parameter(Mandatory = $true)][int]$AppPid,
  [Parameter(Mandatory = $true)][string]$Out,
  [int]$TimeoutSec = 30
)
$ErrorActionPreference = "Stop"
# The JSON carries Greek text: UTF-8 out, whatever the console code page is.
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class MsdDialogWin32 {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
}
"@
$A = [System.Windows.Automation.AutomationElement]
$P = [System.Windows.Automation.PropertyCondition]
$Scope = [System.Windows.Automation.TreeScope]

function Find-Dialog {
  $tops = $A::RootElement.FindAll($Scope::Children, (New-Object $P ($A::ProcessIdProperty, $AppPid)))
  foreach ($top in $tops) {
    if ($top.Current.ClassName -eq "#32770") { return $top }
    foreach ($child in $top.FindAll($Scope::Children, (New-Object $P ($A::ClassNameProperty, "#32770")))) { return $child }
  }
  return $null
}

$deadline = (Get-Date).AddSeconds($TimeoutSec)
$dialog = $null
while (-not $dialog -and (Get-Date) -lt $deadline) {
  $dialog = Find-Dialog
  if (-not $dialog) { Start-Sleep -Milliseconds 300 }
}
if (-not $dialog) { Write-Output '{"found":false}'; exit 2 }
$hwnd = [IntPtr]$dialog.Current.NativeWindowHandle
# Topmost then not topmost: above every other window, no focus taken (SWP_NOMOVE|NOSIZE|NOACTIVATE).
[MsdDialogWin32]::SetWindowPos($hwnd, [IntPtr](-1), 0, 0, 0, 0, 0x0013) | Out-Null
[MsdDialogWin32]::SetWindowPos($hwnd, [IntPtr](-2), 0, 0, 0, 0, 0x0013) | Out-Null
Start-Sleep -Milliseconds 500
$rect = New-Object MsdDialogWin32+RECT
[MsdDialogWin32]::GetWindowRect($hwnd, [ref]$rect) | Out-Null
$w = [Math]::Max(1, $rect.Right - $rect.Left)
$h = [Math]::Max(1, $rect.Bottom - $rect.Top)
$bitmap = New-Object System.Drawing.Bitmap $w, $h
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$graphics.CopyFromScreen($rect.Left, $rect.Top, 0, 0, (New-Object System.Drawing.Size $w, $h))
$bitmap.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
$graphics.Dispose()
$bitmap.Dispose()
$texts = @()
foreach ($el in $dialog.FindAll($Scope::Descendants, [System.Windows.Automation.Condition]::TrueCondition)) {
  $type = $el.Current.ControlType.ProgrammaticName
  $name = $el.Current.Name
  if ($name -and ($type -eq "ControlType.Text" -or $type -eq "ControlType.Button")) { $texts += $name }
}
[pscustomobject]@{
  found = $true
  title = $dialog.Current.Name
  texts = $texts
  width = $w
  height = $h
  file = $Out
} | ConvertTo-Json -Compress
exit 0
