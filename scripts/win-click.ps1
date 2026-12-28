# Sends a single left click at absolute screen coordinates (x, y).
# Sends a left click, or a linear drag when -ToX/-ToY are given.
# Usage: powershell -File scripts/win-click.ps1 -X 920 -Y 480 [-ToX 960 -ToY 480]
param([int]$X, [int]$Y, [int]$ToX, [int]$ToY)
if (-not ('WinKit.NativeDpi' -as [type])) { Add-Type -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();' -Name NativeDpi -Namespace WinKit }
[WinKit.NativeDpi]::SetProcessDPIAware() | Out-Null
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class M {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
}
"@
[M]::SetCursorPos($X, $Y) | Out-Null
Start-Sleep -Milliseconds 80
if ($PSBoundParameters.ContainsKey('ToX')) {
  [M]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)   # left down
  Start-Sleep -Milliseconds 60
  $steps = 12
  for ($i = 1; $i -le $steps; $i++) {
    $px = [int]($X + ($ToX - $X) * $i / $steps); $py = [int]($Y + ($ToY - $Y) * $i / $steps)
    [M]::SetCursorPos($px, $py) | Out-Null
    Start-Sleep -Milliseconds 25
  }
  [M]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)   # left up
  Write-Output "dragged $X,$Y -> $ToX,$ToY"
} else {
  [M]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)   # left down
  Start-Sleep -Milliseconds 60
  [M]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)   # left up
  Write-Output "clicked $X,$Y"
}