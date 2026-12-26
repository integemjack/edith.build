# 盯着屏幕上一块，看它白没白过：一直截到时候，一帧一行（第几毫秒、白的占多少、深的占多少），最白的那一帧存下来。
# 用法：powershell -File tools/flash.ps1 图.png 毫秒 左,上,宽,高
param([string]$Out, [int]$For, [string]$Where)
$ErrorActionPreference = 'Stop'
Add-Type -ReferencedAssemblies System.Drawing @'
using System; using System.Diagnostics; using System.Drawing; using System.Drawing.Imaging; using System.Runtime.InteropServices; using System.Text;
public static class W {
  [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);
  public static string Watch(string file, int time, int x, int y, int w, int h) {
    SetThreadDpiAwarenessContext((IntPtr)(-4));
    var said = new StringBuilder(); var raw = new byte[w * h * 4]; byte[] worst = null; double most = -1; var clock = Stopwatch.StartNew();
    double was = -1; int kept = 0;
    using (var m = new Bitmap(w, h, PixelFormat.Format32bppRgb)) using (var g = Graphics.FromImage(m)) {
      while (clock.ElapsedMilliseconds < time) {
        long at = clock.ElapsedMilliseconds;
        g.CopyFromScreen(x, y, 0, 0, new Size(w, h));
        var d = m.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.ReadOnly, PixelFormat.Format32bppRgb); Marshal.Copy(d.Scan0, raw, 0, raw.Length); m.UnlockBits(d);
        int white = 0, dark = 0, all = 0;
        for (int i = 0; i < raw.Length; i += 12) { int a = raw[i], b = raw[i + 1], c = raw[i + 2]; all++; if (a > 235 && b > 235 && c > 235) white++; else if (a < 60 && b < 60 && c < 60) dark++; }
        double part = 100.0 * white / all;
        said.AppendFormat("{0} {1:0.0} {2:0.0}\n", at, part, 100.0 * dark / all);
        // 变着的时候也存几张
        double now = 100.0 * dark / all;
        if (was >= 0 && Math.Abs(now - was) > 0.8 && kept < 14) m.Save(file.Replace(".png", "-" + (kept++).ToString("00") + ".png"));
        was = now;
        if (part > most) { most = part; worst = (byte[])raw.Clone(); }
      }
      var to = m.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.WriteOnly, PixelFormat.Format32bppRgb); Marshal.Copy(worst, 0, to.Scan0, worst.Length); m.UnlockBits(to); m.Save(file);
    }
    return said.ToString();
  }
}
'@
$x, $y, $w, $h = [int[]]($Where -split ',')
[W]::Watch($Out, $For, $x, $y, $w, $h)
