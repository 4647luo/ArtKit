# Brings a process's main window to the foreground (minimize/restore + SwitchToThisWindow fallback).
# Prints [ok]/[fail] plus the foreground window's pid.
param([string]$ProcessName = 'UDMPaintPRO', [string]$Title = '')
if (-not ('WinKit.NativeDpi' -as [type])) { Add-Type -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();' -Name NativeDpi -Namespace WinKit }
[WinKit.NativeDpi]::SetProcessDPIAware() | Out-Null
Add-Type @"
using System; using System.Text; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class F {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int n);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
  [DllImport("user32.dll")] public static extern void SwitchToThisWindow(IntPtr h, bool alt);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
  public static IntPtr Find(uint pid, string title) {
    IntPtr best = IntPtr.Zero; int area = 0;
    EnumWindows((h, l) => {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p != pid || !IsWindowVisible(h)) return true;
      var sb = new StringBuilder(512); GetWindowText(h, sb, 512); string t = sb.ToString();
      if (t.Length == 0) return true;
      if (title.Length > 0 && !t.Contains(title)) return true;
      RECT r; GetWindowRect(h, out r); int a = (r.R - r.L) * (r.B - r.T);
      if (a > area) { area = a; best = h; }
      return true;
    }, IntPtr.Zero);
    return best;
  }
  public static uint ForegroundPid() { uint p; GetWindowThreadProcessId(GetForegroundWindow(), out p); return p; }
}
"@
$p = Get-Process -Name $ProcessName -ErrorAction Stop | Select-Object -First 1
$h = [F]::Find([uint32]$p.Id, $Title)
if ($h -eq [IntPtr]::Zero) { Write-Output "fail: no window"; exit 1 }
[F]::ShowWindow($h, 9) | Out-Null
[F]::SwitchToThisWindow($h, $true)
[F]::BringWindowToTop($h) | Out-Null
[F]::SetForegroundWindow($h) | Out-Null
Start-Sleep -Milliseconds 350
if ([F]::ForegroundPid() -ne [uint32]$p.Id) {
  [F]::ShowWindow($h, 6) | Out-Null   # SW_MINIMIZE
  Start-Sleep -Milliseconds 150
  [F]::ShowWindow($h, 9) | Out-Null   # SW_RESTORE
  Start-Sleep -Milliseconds 350
  [F]::SwitchToThisWindow($h, $true)
  [F]::SetForegroundWindow($h) | Out-Null
  Start-Sleep -Milliseconds 250
}
$fg = [F]::ForegroundPid()
$r = New-Object F+RECT; [F]::GetWindowRect($h, [ref]$r) | Out-Null
Write-Output ("{0} fgPid={1} targetPid={2} rect={3},{4} {5}x{6}" -f $(if ($fg -eq [uint32]$p.Id) { "[ok]" } else { "[fail]" }), $fg, $p.Id, $r.L, $r.T, ($r.R - $r.L), ($r.B - $r.T))