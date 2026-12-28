# Sends a key chord to the foreground window via SendInput-style keybd_event.
# Usage: powershell -File scripts/win-keys.ps1 -Chord "ctrl+n"   (ctrl | alt | shift | enter | esc | tab | del | f12 | single letters)
param([string]$Chord = 'enter')
if (-not ('WinKit.NativeDpi' -as [type])) { Add-Type -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();' -Name NativeDpi -Namespace WinKit }
[WinKit.NativeDpi]::SetProcessDPIAware() | Out-Null
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class K {
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
}
"@
$vk = @{ ctrl = 0x11; alt = 0x12; shift = 0x10; enter = 0x0D; esc = 0x1B; tab = 0x09; del = 0x2E; f12 = 0x7B; space = 0x20; up = 0x26; down = 0x28; left = 0x25; right = 0x27 }
$parts = $Chord.ToLower().Split('+')
$codes = @()
foreach ($p in $parts) {
  if ($vk.ContainsKey($p)) { $codes += [byte]$vk[$p] }
  elseif ($p.Length -eq 1) { $codes += [byte][char]::ToUpper($p[0]) }
  else { Write-Error "unknown key $p"; exit 1 }
}
foreach ($c in $codes) { [K]::keybd_event($c, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 30 }
[array]::Reverse($codes)
foreach ($c in $codes) { [K]::keybd_event($c, 0, 2, [UIntPtr]::Zero); Start-Sleep -Milliseconds 30 }
Write-Output "keys $Chord"