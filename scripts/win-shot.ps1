# Captures one top-level window of a process to PNG (largest titled window, or -Title substring).
# Usage: powershell -File scripts/win-shot.ps1 -ProcessName UDMPaintPRO -Out target\udm-win.png [-Foreground] [-Title 优动漫]
param([string]$ProcessName = 'UDMPaintPRO', [string]$Out = 'udm-win.png', [switch]$Foreground, [string]$Title = '')
if (-not ('WinKit.NativeDpi' -as [type])) { Add-Type -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();' -Name NativeDpi -Namespace WinKit }
[WinKit.NativeDpi]::SetProcessDPIAware() | Out-Null
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class W {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int n);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  public static List<IntPtr> List(uint pid) {
    var res = new List<IntPtr>();
    EnumWindows((h, l) => {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p == pid && IsWindowVisible(h)) res.Add(h);
      return true;
    }, IntPtr.Zero);
    return res;
  }
}
"@
$p = Get-Process -Name $ProcessName -ErrorAction Stop | Select-Object -First 1
$best = [IntPtr]::Zero; $bestArea = 0
foreach ($h in [W]::List([uint32]$p.Id)) {
  $sb = New-Object System.Text.StringBuilder 512
  [W]::GetWindowText($h, $sb, 512) | Out-Null
  $t = $sb.ToString()
  if ($t.Length -eq 0) { continue }
  if ($Title -and ($t -notlike "*$Title*")) { continue }
  $r = New-Object W+RECT
  [W]::GetWindowRect($h, [ref]$r) | Out-Null
  $a = ($r.R - $r.L) * ($r.B - $r.T)
  if ($a -gt $bestArea) { $bestArea = $a; $best = $h; $bestTitle = $t }
}
if ($best -eq [IntPtr]::Zero) { Write-Error "no window for $ProcessName"; exit 1 }
if ($Foreground) { [W]::ShowWindow($best, 9) | Out-Null; [W]::SetForegroundWindow($best) | Out-Null; Start-Sleep -Milliseconds 500 }
$r = New-Object W+RECT
[W]::GetWindowRect($best, [ref]$r) | Out-Null
$w = $r.R - $r.L; $hh = $r.B - $r.T
$bmp = New-Object System.Drawing.Bitmap $w, $hh
$g = [System.Drawing.Graphics]::FromImage($bmp)
if ($Foreground) {
  $g.CopyFromScreen($r.L, $r.T, 0, 0, (New-Object System.Drawing.Size $w, $hh))
} else {
  $hdc = $g.GetHdc(); [W]::PrintWindow($best, $hdc, 2) | Out-Null; $g.ReleaseHdc($hdc)
}
$bmp.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose(); $bmp.Dispose()
Write-Output "$Out ${w}x${hh} at $($r.L),$($r.T) pid=$($p.Id) title=$bestTitle"