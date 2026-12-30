# The screen of a computer on GitHub as people have theirs: screen.ps1 [WIDTH HEIGHT [PERCENT]]. It is 1024 by 768 at first.
# The size of text is changed the way Settings does it, for which Windows has no documented call: a step up or down from what it recommends.
param([int]$Width = 1920, [int]$Height = 1080, [int]$Percent = 100)
$ErrorActionPreference = 'Stop'
Set-DisplayResolution -Width $Width -Height $Height -Force; Start-Sleep 2
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Scale {
  [DllImport("user32.dll")] static extern int GetDisplayConfigBufferSizes(uint f, out uint p, out uint m);
  [DllImport("user32.dll")] static extern int QueryDisplayConfig(uint f, ref uint p, byte[] paths, ref uint m, byte[] modes, IntPtr id);
  [DllImport("user32.dll")] static extern int DisplayConfigGetDeviceInfo(byte[] d);
  [DllImport("user32.dll")] static extern int DisplayConfigSetDeviceInfo(byte[] d);
  static readonly int[] Steps = { 100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500 };
  static void Put(byte[] b, int at, int v) { BitConverter.GetBytes(v).CopyTo(b, at); }
  public static string To(int percent) {
    uint p, m; int e = GetDisplayConfigBufferSizes(2, out p, out m); if (e != 0) return "no screens: " + e;
    // A path has 72 bytes and begins with the adapter (8) and the number of the source (4). A mode has 64.
    byte[] paths = new byte[72 * p], modes = new byte[64 * m]; e = QueryDisplayConfig(2, ref p, paths, ref m, modes, IntPtr.Zero); if (e != 0) return "no screens: " + e;
    byte[] get = new byte[32]; Put(get, 0, -3); Put(get, 4, 32); Array.Copy(paths, 0, get, 8, 12);
    e = DisplayConfigGetDeviceInfo(get); if (e != 0) return "it does not say its size of text: " + e;
    int least = BitConverter.ToInt32(get, 20), now = BitConverter.ToInt32(get, 24), most = BitConverter.ToInt32(get, 28), want = Array.IndexOf(Steps, percent) + least;
    if (want > most) return "no more than " + Steps[most - least] + " percent here";
    byte[] set = new byte[24]; Put(set, 0, -4); Put(set, 4, 24); Array.Copy(paths, 0, set, 8, 12); Put(set, 20, want);
    e = DisplayConfigSetDeviceInfo(set); return e == 0 ? "" : "it was not changed: " + e;
  }
}
'@
$said = [Scale]::To($Percent)
if ($said) { "FAIL the screen at $Percent percent: $said"; exit 1 }
Start-Sleep 2; "ok   a screen of $Width by $Height at $Percent percent"
