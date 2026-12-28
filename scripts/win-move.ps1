# Moves / resizes the largest titled window of a process (physical pixels, DPI-aware).
# Usage: powershell -File scripts/win-move.ps1 -ProcessName Photoshop -Title 未标题 -X 0 -Y 0 -W 2400 -H 1300
param([string]$ProcessName = 'Photoshop', [string]$Title = '', [int]$X = 0, [int]$Y = 0, [int]$W = 2400, [int]$Hgt = 1300)
Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class WinMove {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int n);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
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
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int n);
  public static string Move(IntPtr h, int x, int y, int w, int hh) {
    ShowWindow(h, 9); System.Threading.Thread.Sleep(250);
    bool ok = SetWindowPos(h, IntPtr.Zero, x, y, w, hh, 0x0004 | 0x0040);
    RECT r; GetWindowRect(h, out r);
    return "ok=" + ok + " rect=" + r.L + "," + r.T + "," + r.R + "," + r.B;
  }
}
"@
[WinMove]::SetProcessDPIAware() | Out-Null
$p = Get-Process -Name $ProcessName -ErrorAction Stop | Select-Object -First 1
$h = [WinMove]::Find([uint32]$p.Id, $Title)
if ($h -eq [IntPtr]::Zero) { Write-Output 'no-window'; exit 1 }
Write-Output ([WinMove]::Move($h, $X, $Y, $W, $Hgt))

