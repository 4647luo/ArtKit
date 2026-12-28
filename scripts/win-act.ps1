# Focus + act + capture in ONE process (foreground is only reliable within one process).
# Usage: powershell -File scripts/win-act.ps1 -ProcessName UDMPaintPRO -Title 优动漫
#          [-Keys "ctrl+n,enter"] [-Click "x,y"] [-Drag "x1,y1,x2,y2"] [-Wait 600]
#          [-Focus] [-Out target\shot.png]   (physical screen pixels; DPI-aware)
param([string]$ProcessName = 'UDMPaintPRO', [string]$Title = '', [string]$Keys = '', [string]$Click = '', [string]$Drag = '', [int]$Wait = 500, [switch]$Focus, [string]$Out = '', [switch]$NoFocus)
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class A {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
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
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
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
  public static uint FgPid() { uint p; GetWindowThreadProcessId(GetForegroundWindow(), out p); return p; }
  public static bool Focus(IntPtr h) {
    ShowWindow(h, 9); SwitchToThisWindow(h, true); BringWindowToTop(h); SetForegroundWindow(h);
    return GetForegroundWindow() == h;
  }
  public static void Click(int x, int y) {
    SetCursorPos(x, y); System.Threading.Thread.Sleep(90);
    mouse_event(2, 0, 0, 0, UIntPtr.Zero); System.Threading.Thread.Sleep(70); mouse_event(4, 0, 0, 0, UIntPtr.Zero);
  }
  public static void Drag(int x1, int y1, int x2, int y2) {
    SetCursorPos(x1, y1); System.Threading.Thread.Sleep(120);
    mouse_event(2, 0, 0, 0, UIntPtr.Zero); System.Threading.Thread.Sleep(90);
    int steps = 24;
    for (int i = 1; i <= steps; i++) { SetCursorPos(x1 + (x2 - x1) * i / steps, y1 + (y2 - y1) * i / steps); System.Threading.Thread.Sleep(18); }
    System.Threading.Thread.Sleep(90); mouse_event(4, 0, 0, 0, UIntPtr.Zero);
  }
  public static void Chord(string chord) {
    var vk = new System.Collections.Generic.Dictionary<string, byte> { {"ctrl",0x11},{"alt",0x12},{"shift",0x10},{"enter",0x0D},{"esc",0x1B},{"tab",0x09},{"del",0x2E},{"space",0x20},{"up",0x26},{"down",0x28},{"left",0x25},{"right",0x27} };
    var parts = chord.ToLower().Split('+'); var codes = new System.Collections.Generic.List<byte>();
    foreach (var p in parts) { if (vk.ContainsKey(p)) codes.Add(vk[p]); else if (p.Length == 1) codes.Add((byte)char.ToUpper(p[0])); }
    foreach (var c in codes) { keybd_event(c, 0, 0, UIntPtr.Zero); System.Threading.Thread.Sleep(35); }
    codes.Reverse();
    foreach (var c in codes) { keybd_event(c, 0, 2, UIntPtr.Zero); System.Threading.Thread.Sleep(35); }
  }
}
"@
[A]::SetProcessDPIAware() | Out-Null
$p = Get-Process -Name $ProcessName -ErrorAction Stop | Select-Object -First 1
$h = [A]::Find([uint32]$p.Id, $Title)
if ($h -eq [IntPtr]::Zero) { Write-Output "no-window"; exit 1 }
if (-not $NoFocus) {
  $ok = [A]::Focus($h)
  if (-not $ok) { Start-Sleep -Milliseconds 120; [A]::ShowWindow($h, 6) | Out-Null; Start-Sleep -Milliseconds 200; $ok = [A]::Focus($h) }
  Start-Sleep -Milliseconds 250
  Write-Output ("focus=" + $ok + " fgPid=" + [A]::FgPid() + " target=" + $p.Id)
}
if ($Drag) { $a = $Drag.Split(','); [A]::Drag([int]$a[0], [int]$a[1], [int]$a[2], [int]$a[3]); Write-Output "drag $Drag" }
if ($Click) { $a = $Click.Split(','); [A]::Click([int]$a[0], [int]$a[1]); Write-Output "click $Click" }
if ($Keys) { foreach ($k in $Keys.Split(',')) { [A]::Chord($k.Trim()); Start-Sleep -Milliseconds 150; Write-Output "keys $($k.Trim())" } }
Start-Sleep -Milliseconds $Wait
if ($Out) {
  $r = New-Object A+RECT; [A]::GetWindowRect($h, [ref]$r) | Out-Null
  $w = $r.R - $r.L; $hh = $r.B - $r.T
  $bmp = New-Object System.Drawing.Bitmap $w, $hh
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($r.L, $r.T, 0, 0, (New-Object System.Drawing.Size $w, $hh))
  $bmp.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png); $g.Dispose(); $bmp.Dispose()
  Write-Output "shot $Out ${w}x${hh} at $($r.L),$($r.T)"
}