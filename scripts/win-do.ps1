# One-process helper: optionally place window, focus, run steps, PrintWindow capture.
# Usage: powershell -File scripts/win-do.ps1 -ProcessName Photoshop -Title 未标题 -Place "40,10,2300,1250"
#          -Steps "click 63,386|drag 700,500,1100,500|sleep 300|key x|key ctrl+z" -Out target\shot.png
# Coordinates are physical screen pixels (DPI-aware). Keys: letters / ctrl+z / enter / esc / tab / space.
param([string]$ProcessName = 'Photoshop', [string]$Title = '', [string]$Place = '', [string]$Steps = '', [string]$Out = '', [int]$Wait = 400)
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class Do {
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
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  public static uint FgPid() { uint p; GetWindowThreadProcessId(GetForegroundWindow(), out p); return p; }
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
  public static bool Focus(IntPtr h) {
    ShowWindow(h, 9); SwitchToThisWindow(h, true); BringWindowToTop(h); SetForegroundWindow(h);
    return GetForegroundWindow() == h;
  }
  public static void Click(int x, int y) {
    SetCursorPos(x, y); System.Threading.Thread.Sleep(70);
    mouse_event(2, 0, 0, 0, UIntPtr.Zero); System.Threading.Thread.Sleep(60); mouse_event(4, 0, 0, 0, UIntPtr.Zero);
  }
  public static void Drag(int x1, int y1, int x2, int y2) {
    SetCursorPos(x1, y1); System.Threading.Thread.Sleep(90);
    mouse_event(2, 0, 0, 0, UIntPtr.Zero); System.Threading.Thread.Sleep(70);
    int steps = 24;
    for (int i = 1; i <= steps; i++) { SetCursorPos(x1 + (x2 - x1) * i / steps, y1 + (y2 - y1) * i / steps); System.Threading.Thread.Sleep(16); }
    System.Threading.Thread.Sleep(70); mouse_event(4, 0, 0, 0, UIntPtr.Zero);
  }
  public static void Chord(string chord) {
    var vk = new System.Collections.Generic.Dictionary<string, byte> { {"ctrl",0x11},{"alt",0x12},{"shift",0x10},{"enter",0x0D},{"esc",0x1B},{"tab",0x09},{"del",0x2E},{"space",0x20},{"up",0x26},{"down",0x28},{"left",0x25},{"right",0x27},{"[",0xDB},{"]",0xDD} };
    var parts = chord.ToLower().Split('+'); var codes = new System.Collections.Generic.List<byte>();
    foreach (var p in parts) { if (vk.ContainsKey(p)) codes.Add(vk[p]); else if (p.Length == 1) codes.Add((byte)char.ToUpper(p[0])); }
    foreach (var c in codes) { keybd_event(c, 0, 0, UIntPtr.Zero); System.Threading.Thread.Sleep(30); }
    codes.Reverse();
    foreach (var c in codes) { keybd_event(c, 0, 2, UIntPtr.Zero); System.Threading.Thread.Sleep(30); }
  }
}
"@
[Do]::SetProcessDPIAware() | Out-Null
$p = Get-Process -Name $ProcessName -ErrorAction Stop | Select-Object -First 1
$h = [Do]::Find([uint32]$p.Id, $Title)
if ($h -eq [IntPtr]::Zero) { Write-Output 'no-window'; exit 1 }
if ($Place) {
  [Do]::ShowWindow($h, 9) | Out-Null; Start-Sleep -Milliseconds 250
  $a = $Place.Split(','); [Do]::SetWindowPos($h, [IntPtr]::Zero, [int]$a[0], [int]$a[1], [int]$a[2], [int]$a[3], 0x0004) | Out-Null
  Start-Sleep -Milliseconds 300
}
$ok = [Do]::Focus($h)
if (-not $ok) { Start-Sleep -Milliseconds 120; [Do]::ShowWindow($h, 6) | Out-Null; Start-Sleep -Milliseconds 200; $ok = [Do]::Focus($h) }
Start-Sleep -Milliseconds 200
Write-Output ("focus=" + $ok + " fgPid=" + [Do]::FgPid() + " target=" + $p.Id)
foreach ($s in ($Steps -split '\|')) {
  $t = $s.Trim(); if ($t -eq '') { continue }
  $sp = $t.IndexOf(' ')
  if ($sp -lt 0) { $cmd = $t; $arg = '' } else { $cmd = $t.Substring(0, $sp); $arg = $t.Substring($sp + 1) }
  switch ($cmd) {
    'click' { $a = $arg.Split(','); [Do]::Click([int]$a[0], [int]$a[1]); Write-Output "click $arg" }
    'drag'  { $a = $arg.Split(','); [Do]::Drag([int]$a[0], [int]$a[1], [int]$a[2], [int]$a[3]); Write-Output "drag $arg" }
    'key'   { [Do]::Chord($arg); Write-Output "key $arg" }
    'sleep' { Start-Sleep -Milliseconds ([int]$arg); Write-Output "sleep $arg" }
    'focus' { [Do]::Focus($h) | Out-Null; Write-Output "refocus" }
  }
  if ($cmd -ne 'sleep') { Start-Sleep -Milliseconds 60 }
}
Start-Sleep -Milliseconds $Wait
if ($Out) {
  $r = New-Object Do+RECT; [Do]::GetWindowRect($h, [ref]$r) | Out-Null
  $w = $r.R - $r.L; $hh = $r.B - $r.T
  $bmp = New-Object System.Drawing.Bitmap $w, $hh
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $hdc = $g.GetHdc(); [Do]::PrintWindow($h, $hdc, 2) | Out-Null; $g.ReleaseHdc($hdc)
  $bmp.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png); $g.Dispose(); $bmp.Dispose()
  Write-Output "shot $Out ${w}x${hh} at $($r.L),$($r.T) fgPid=$([Do]::FgPid())"
}
