# 在 Windows 上照人的样子操作一个窗口。用法：powershell -File tools/win.ps1 <pid> 一串动作
#   tree               读屏软件看得到的：种类、名字、值、在哪
#   press:名字         按（名字开头对上就行；没有能按的就点它中间）
#   set:名字=字        往输入框里填
#   move:x,y  click:x,y  double:x,y  right:x,y  drag:x,y,x,y  pull:（同 drag，慢慢拖）  wheel:x,y,格数    屏幕上的点
#   key:^k             SendKeys 的写法；vk:nihao 一个个真按下去（输入法收得到），空格也行
#   lang:0804          换成这种语言的输入法
#   taskbar            说「任务栏重建了」（资源管理器重开、改放大比例时系统会说）
#   where:名字         它的正中间在屏幕上哪；rects 几个窗口一个一行
#   rect               窗口在哪、每英寸多少点；place:x,y,w,h 挪过去
#   screen:w,h         改屏幕多大；scale:n 放大到推荐的往上第几档（1 是 125%，2 是 150%）。单独用，pid 给 0 也行
#   shot:文件          整个屏幕
#   sleep:毫秒
param([int]$Id)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms, System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class U {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
  [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);
  [DllImport("user32.dll")] public static extern bool SystemParametersInfoW(uint a, int n, IntPtr p, uint f);
  [DllImport("user32.dll")] public static extern void keybd_event(byte k, byte scan, uint f, IntPtr e);
  [DllImport("user32.dll")] public static extern uint MapVirtualKeyW(uint k, uint t);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr LoadKeyboardLayoutW(string id, uint f);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern uint RegisterWindowMessageW(string n);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, int d, IntPtr e);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsHungAppWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern void SwitchToThisWindow(IntPtr h, bool alt);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h, int how);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] public static extern IntPtr GetKeyboardLayout(uint t);
  public static string Front() { uint p; var t = GetWindowThreadProcessId(GetForegroundWindow(), out p); return p + " 键盘 " + GetKeyboardLayout(t).ToString("x"); }
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetWindowDpiAwarenessContext(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetAwarenessFromDpiAwarenessContext(IntPtr c);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int l, t, r, b; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hh, bool r);
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] public struct DEVMODE {
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string name; public short spec, driver, size, extra; public int fields, x, y, orient, fixedOut;
    public short color, duplex, yres, tt, collate; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string form; public short pixels; public int bits, width, height, flags, hz;
    public int icm, intent, media, dither, r1, r2, pw, ph;
  }
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int EnumDisplaySettingsW(string d, int n, ref DEVMODE m);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int ChangeDisplaySettingsW(ref DEVMODE m, int f);
  public static int Screen(int w, int h) {
    var m = new DEVMODE(); m.size = (short)Marshal.SizeOf(typeof(DEVMODE)); EnumDisplaySettingsW(null, -1, ref m); m.width = w; m.height = h; m.fields = 0x180000; return ChangeDisplaySettingsW(ref m, 0);
  }
}
'@
[void][U]::SetProcessDpiAwarenessContext([IntPtr]-4); [void][U]::SetThreadDpiAwarenessContext([IntPtr]-4)
$A = [System.Windows.Automation.AutomationElement]
$S = [System.Windows.Automation.TreeScope]
$mine = New-Object System.Windows.Automation.PropertyCondition($A::ProcessIdProperty, $Id)
if ($args.Count -eq 1 -and $args[0] -match '^screen:(\d+),(\d+)$') { "屏幕改成 $($Matches[1])x$($Matches[2])：$([U]::Screen($Matches[1], $Matches[2]))"; exit 0 }
if ($args.Count -eq 1 -and $args[0] -eq 'full') { "拖动时显示窗口内容：$([U]::SystemParametersInfoW(0x25, 1, [IntPtr]::Zero, 2))"; exit 0 }
if ($args.Count -eq 1 -and $args[0] -match '^scale:(\d)$') { "放大往上 $($Matches[1]) 档：$([U]::SystemParametersInfoW(0x9F, $Matches[1], [IntPtr]::Zero, 1))"; exit 0 }
$tops = $A::RootElement.FindAll($S::Children, $mine)
if ($tops.Count -eq 0) { Write-Output "没有窗口"; exit 1 }
# 藏着的小窗（托盘图标、收消息的）也在里面：最大的那个才是
$win = $tops | Sort-Object { $r = $_.Current.BoundingRectangle; $r.Width * $r.Height } -Descending | Select-Object -First 1
$handle = [IntPtr]$win.Current.NativeWindowHandle
$all = { $win.FindAll($S::Descendants, [System.Windows.Automation.Condition]::TrueCondition) }
function Find([string]$name) {
  # 名字正好是它的先要：标题「卸载 EDITH」在按钮「卸载」前面
  $like = $null
  foreach ($e in (& $all)) { $its = $e.Current.Name; if ($its -eq $name) { return $e }; if (-not $like -and $its -and $its.StartsWith($name)) { $like = $e } }
  if ($like) { return $like }
  # 另开着的窗口里的（可能是刚才那一步才开出来的，重新数）
  foreach ($t in $A::RootElement.FindAll($S::Children, $mine)) { if ($t -ne $win) { foreach ($e in $t.FindAll($S::Descendants, [System.Windows.Automation.Condition]::TrueCondition)) { if ($e.Current.Name -and $e.Current.Name.StartsWith($name)) { return $e } } } }
  Write-Output "没有「$name」" | Out-Host; return $null
}
function Mouse([uint32[]]$flags, [int]$x, [int]$y) {
  [void][U]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 80
  foreach ($f in $flags) { [U]::mouse_event($f, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 40 }
}
[void][U]::SetForegroundWindow($handle)
# 别人在前面时系统不让抢：换一个办法
if ([U]::GetForegroundWindow() -ne $handle) { [U]::SwitchToThisWindow($handle, $true); Start-Sleep -Milliseconds 300 }
# 还抢不到（GitHub 的机器前面挡着它自己的黑窗口）：把那个收起来。前面的要是它自己另一个窗口就别动：刚开起来时找到的可能是藏着的小窗，会把它的主窗口收了
$front = [U]::GetForegroundWindow(); $whose = [uint32]0; [void][U]::GetWindowThreadProcessId($front, [ref]$whose)
if ($front -ne $handle -and $whose -ne $Id) { [void][U]::ShowWindowAsync($front, 6); Start-Sleep -Milliseconds 400; [void][U]::SetForegroundWindow($handle); Start-Sleep -Milliseconds 200 }
foreach ($step in $args) {
  $do, $what = $step -split ':', 2
  switch ($do) {
    'tree' {
      foreach ($e in (& $all)) {
        $c = $e.Current; $value = ''; $p = $null
        if ($e.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$p)) { $value = '=' + $p.Current.Value }
        $r = $c.BoundingRectangle
        if ($c.Name -or $value) { '{0} 「{1}」{2} {3:0},{4:0} {5:0}x{6:0}' -f $c.ControlType.ProgrammaticName.Split('.')[1], $c.Name, $value, $r.X, $r.Y, $r.Width, $r.Height }
      }
    }
    'press' {
      $e = Find $what; $p = $null
      if ($e) {
        if ($e.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$p)) { $p.Invoke() }
        elseif ($e.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$p)) { $p.Toggle() }
        else { $r = $e.Current.BoundingRectangle; Mouse @(2, 4) ($r.X + $r.Width / 2) ($r.Y + $r.Height / 2) }
      }
    }
    'set' {
      $name, $text = $what -split '=', 2
      $e = Find $name; $p = $null
      if ($e) { if ($e.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$p)) { $p.SetValue($text) } else { "「$name」填不了字" } }
    }
    # 末了真动一下：光是放过去的，系统不当有人停在上面（贴靠布局不出来）
    'move' { $x, $y = $what -split ','; Mouse @() $x $y; [U]::mouse_event(1, 1, 0, 0, [IntPtr]::Zero) }
    'click' { $x, $y = $what -split ','; Mouse @(2, 4) $x $y }
    'double' { $x, $y = $what -split ','; Mouse @(2, 4, 2, 4) $x $y }
    'right' { $x, $y = $what -split ','; Mouse @(8, 16) $x $y }
    'drag' {
      $x, $y, $tx, $ty = [int[]]($what -split ','); Mouse @(2) $x $y
      1..10 | ForEach-Object { [void][U]::SetCursorPos($x + ($tx - $x) * $_ / 10, $y + ($ty - $y) * $_ / 10); Start-Sleep -Milliseconds 30 }
      Mouse @(4) $tx $ty
    }
    'pull' {
      $x, $y, $tx, $ty = [int[]]($what -split ','); Mouse @(2) $x $y
      1..60 | ForEach-Object { [void][U]::SetCursorPos($x + ($tx - $x) * $_ / 60, $y + ($ty - $y) * $_ / 60); Start-Sleep -Milliseconds 15 }
      Mouse @(4) $tx $ty
    }
    'wheel' { $x, $y, $n = [int[]]($what -split ','); [void][U]::SetCursorPos($x, $y); [U]::mouse_event(0x800, 0, 0, $n * 120, [IntPtr]::Zero) }
    'key' { [System.Windows.Forms.SendKeys]::SendWait($what) }
    'vk' {
      "按键到 $([U]::Front())（要的是 $Id）"
      foreach ($c in $what.ToUpper().ToCharArray()) {
        $scan = [U]::MapVirtualKeyW([byte]$c, 0)
        [U]::keybd_event([byte]$c, $scan, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 40; [U]::keybd_event([byte]$c, $scan, 2, [IntPtr]::Zero); Start-Sleep -Milliseconds 80
      }
    }
    'down' { [U]::keybd_event([byte][char]$what, [U]::MapVirtualKeyW([byte][char]$what, 0), 0, [IntPtr]::Zero) }
    'up' { [U]::keybd_event([byte][char]$what, [U]::MapVirtualKeyW([byte][char]$what, 0), 2, [IntPtr]::Zero) }
    'taskbar' { [void][U]::PostMessageW($handle, [U]::RegisterWindowMessageW('TaskbarCreated'), [IntPtr]::Zero, [IntPtr]::Zero) }
    'lang' { $l = [U]::LoadKeyboardLayoutW("0000$what", 1); "输入法 $what：$l"; [void][U]::PostMessageW($handle, 0x50, [IntPtr]::Zero, $l) }
    'where' { $e = Find $what; if ($e) { $r = $e.Current.BoundingRectangle; '{0:0},{1:0}' -f ($r.X + $r.Width / 2), ($r.Y + $r.Height / 2) } }
    'rects' { foreach ($t in $A::RootElement.FindAll($S::Children, $mine)) { $r = $t.Current.BoundingRectangle; if ($r.Width -gt 200) { '{0:0},{1:0},{2:0},{3:0} {4}' -f $r.X, $r.Y, $r.Width, $r.Height, $t.Current.Name } } }
    'rect' { $r = New-Object U+RECT; [void][U]::GetWindowRect($handle, [ref]$r); $dpi = [U]::GetDpiForWindow($handle); $as = [U]::GetAwarenessFromDpiAwarenessContext([U]::GetWindowDpiAwarenessContext($handle)); '{0:0},{1:0},{2:0},{3:0} {4} dpi={5}/{6}' -f $r.l, $r.t, ($r.r - $r.l), ($r.b - $r.t), $win.Current.Name, $dpi, $as }
    'place' { $x, $y, $w, $h = [int[]]($what -split ','); [void][U]::MoveWindow($handle, $x, $y, $w, $h, $true) }
    'shot' {
      $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
      $m = New-Object System.Drawing.Bitmap $b.Width, $b.Height
      $g = [System.Drawing.Graphics]::FromImage($m); $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size); $m.Save($what); $g.Dispose(); $m.Dispose()
    }
    'sleep' { Start-Sleep -Milliseconds ([int]$what) }
    default { "不认识 $step" }
  }
}
if ([U]::IsHungAppWindow($handle)) { "窗口没反应了" }
