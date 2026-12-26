# 盯着冒出来的每一个窗口，一闪就没的也记下：时刻（毫秒）、种类、标题、哪个程序、多大。
# 用法：powershell -File tools/pops.ps1 记到哪。那个文件旁边多了个「文件名.停」就结束
param([string]$Out)
$ErrorActionPreference = 'Stop'
Add-Type -ReferencedAssemblies System.Windows.Forms @'
using System; using System.Diagnostics; using System.IO; using System.Runtime.InteropServices; using System.Text; using System.Windows.Forms;
public static class P {
  delegate void Seen(IntPtr hook, uint what, IntPtr h, int obj, int child, uint thread, uint time);
  [DllImport("user32.dll")] static extern IntPtr SetWinEventHook(uint from, uint to, IntPtr mod, Seen f, uint pid, uint thread, uint flags);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h, uint how);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [StructLayout(LayoutKind.Sequential)] struct R { public int a, b, c, d; }
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int what, out int v, int n);
  static Seen keep; static StreamWriter to;
  static void Note(IntPtr hook, uint what, IntPtr h, int obj, int child, uint thread, uint time) {
    if (obj != 0 || child != 0 || GetAncestor(h, 2) != h) return;
    var c = new StringBuilder(200); var t = new StringBuilder(300); uint p; R r; int cloak = 0;
    GetClassNameW(h, c, 200); GetWindowTextW(h, t, 300); GetWindowThreadProcessId(h, out p); GetWindowRect(h, out r); DwmGetWindowAttribute(h, 14, out cloak, 4);
    string who; try { who = Process.GetProcessById((int)p).ProcessName; } catch { who = "已经没了"; }
    to.WriteLine("{0}|{1}|{2}|{3}|{4}|{5}|{6}x{7}|{8}", (DateTime.UtcNow - new DateTime(1970, 1, 1)).TotalMilliseconds.ToString("0"), what == 0x8002 ? "出来" : "没了", c, t, who, p, r.c - r.a, r.d - r.b, cloak != 0 ? "藏着" : IsWindowVisible(h) ? "" : "不可见");
    to.Flush();
  }
  public static void Watch(string file) {
    to = new StreamWriter(file, false, new UTF8Encoding(false)); keep = Note;
    SetWinEventHook(0x8002, 0x8003, IntPtr.Zero, keep, 0, 0, 0);
    to.WriteLine("0|开始"); to.Flush();
    var t = new System.Windows.Forms.Timer { Interval = 200 }; t.Tick += (a, b) => { if (File.Exists(file + ".停")) Application.Exit(); }; t.Start();
    Application.Run(); to.Close();
  }
}
'@
[P]::Watch($Out)
