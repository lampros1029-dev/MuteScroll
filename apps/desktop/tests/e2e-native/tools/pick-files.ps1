# Picks files in the app's native "Choose files" dialog (test harness only, never the app): finds
# the dialog of process -AppPid with UI Automation, opens -Folder in it, then puts the quoted
# -Names in "File name" and presses Open. The dialog's controls show up in UI Automation as
# panes without patterns, so the text goes in with WM_SETTEXT and Open is pressed with BM_CLICK
# (no focus or keystrokes needed).
#   powershell -NoProfile -File tools/pick-files.ps1 -AppPid 1234 -Folder <folder> -Names "a.txt|b.json"
param(
  [Parameter(Mandatory = $true)][int]$AppPid,
  [Parameter(Mandatory = $true)][string]$Folder,
  [Parameter(Mandatory = $true)][string]$Names,
  [int]$TimeoutSec = 30
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class MsdPickWin32 {
  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  public static extern IntPtr SendMessage(IntPtr hWnd, uint msg, IntPtr wParam, string lParam);
  [DllImport("user32.dll")]
  public static extern IntPtr SendMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
}
"@
$A = [System.Windows.Automation.AutomationElement]
$P = [System.Windows.Automation.PropertyCondition]
$Scope = [System.Windows.Automation.TreeScope]
$WM_SETTEXT = 0x000C
$BM_CLICK = 0x00F5

function Find-Control($root, [string]$id, [string]$class, $scope) {
  $both = New-Object System.Windows.Automation.AndCondition ((New-Object $P ($A::AutomationIdProperty, $id)), (New-Object $P ($A::ClassNameProperty, $class)))
  return $root.FindFirst($scope, $both)
}

# The file dialog is owned by the app window, so UI Automation lists it under that window. It is
# the #32770 window with a "File name" box (id 1148).
function Find-Dialog {
  $tops = $A::RootElement.FindAll($Scope::Children, (New-Object $P ($A::ProcessIdProperty, $AppPid)))
  foreach ($top in $tops) {
    $candidates = @()
    if ($top.Current.ClassName -eq "#32770") { $candidates += $top }
    foreach ($child in $top.FindAll($Scope::Children, (New-Object $P ($A::ClassNameProperty, "#32770")))) { $candidates += $child }
    foreach ($dialog in $candidates) {
      if (Find-Control $dialog "1148" "Edit" $Scope::Descendants) { return $dialog }
    }
  }
  return $null
}

function Submit($dialog, [string]$text) {
  $edit = Find-Control $dialog "1148" "Edit" $Scope::Descendants
  $open = Find-Control $dialog "1" "Button" $Scope::Children
  if (-not $edit -or -not $open) { throw "the dialog has no File name box or Open button" }
  [MsdPickWin32]::SendMessage([IntPtr]$edit.Current.NativeWindowHandle, $WM_SETTEXT, [IntPtr]::Zero, $text) | Out-Null
  [MsdPickWin32]::SendMessage([IntPtr]$open.Current.NativeWindowHandle, $BM_CLICK, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
}

$deadline = (Get-Date).AddSeconds($TimeoutSec)
$dialog = $null
while (-not $dialog -and (Get-Date) -lt $deadline) {
  $dialog = Find-Dialog
  if (-not $dialog) { Start-Sleep -Milliseconds 300 }
}
if (-not $dialog) { Write-Output "NO_DIALOG"; exit 2 }
Write-Output ("DIALOG " + $dialog.Current.Name)
Submit $dialog $Folder
Start-Sleep -Milliseconds 1500
$list = ($Names.Split("|") | ForEach-Object { '"' + $_ + '"' }) -join " "
Submit $dialog $list
for ($i = 0; $i -lt 50; $i++) {
  Start-Sleep -Milliseconds 200
  if (-not (Find-Dialog)) { Write-Output "PICKED $list"; exit 0 }
}
Write-Output "STILL_OPEN"
exit 3
