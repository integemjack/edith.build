# 在 GitHub 的 Windows 机器上多接一块假的屏幕，试两块屏幕用。驱动是微软自己的例子（Windows-driver-samples 里的 IndirectDisplay），当场编、当场签。只在用完就扔的机器上用：要装一张自己做的证书。
# 用法：tools/screens.ps1 build | add | remove（像拔了线）| list（每块一行：左,上,宽,高 放大几倍；按从左到右）| scale 第几块 百分之几（同上，从 1 数）
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$do, $a, $b = $args
$at = Join-Path $env:TEMP 'idd'
Add-Type @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class D {
  [DllImport("user32.dll")] static extern int GetDisplayConfigBufferSizes(uint f, out uint p, out uint m);
  [DllImport("user32.dll")] static extern int QueryDisplayConfig(uint f, ref uint p, byte[] ps, ref uint m, byte[] ms, IntPtr t);
  [DllImport("user32.dll")] static extern int SetDisplayConfig(uint p, IntPtr ps, uint m, IntPtr ms, uint f);
  [DllImport("user32.dll")] static extern int DisplayConfigGetDeviceInfo(byte[] b);
  [DllImport("user32.dll")] static extern int DisplayConfigSetDeviceInfo(byte[] b);
  static readonly int[] Steps = { 100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500 };
  public class One { public int x, y, w, h, scale, low; public byte[] head; }
  static void Put(byte[] b, int at, int v) { BitConverter.GetBytes(v).CopyTo(b, at); }
  public static List<One> All() {
    uint p, m; GetDisplayConfigBufferSizes(2, out p, out m);
    var ps = new byte[p * 72]; var ms = new byte[m * 64]; QueryDisplayConfig(2, ref p, ps, ref m, ms, IntPtr.Zero);
    var all = new List<One>();
    for (int i = 0; i < p; i++) {
      // 问放大几倍的那一条系统没公开：-3 问，-4 改
      var ask = new byte[32]; Put(ask, 0, -3); Put(ask, 4, 32); Array.Copy(ps, i * 72, ask, 8, 12); DisplayConfigGetDeviceInfo(ask);
      int low = BitConverter.ToInt32(ask, 20), now = BitConverter.ToInt32(ask, 24), at = BitConverter.ToInt32(ps, i * 72 + 12) * 64 + 16;
      var head = new byte[12]; Array.Copy(ps, i * 72, head, 0, 12);
      all.Add(new One { w = BitConverter.ToInt32(ms, at), h = BitConverter.ToInt32(ms, at + 4), x = BitConverter.ToInt32(ms, at + 12), y = BitConverter.ToInt32(ms, at + 16), low = low, scale = Steps[Math.Abs(low) + now], head = head });
    }
    all.Sort((a, b) => a.x.CompareTo(b.x));
    return all;
  }
  public static int Scale(int which, int to) {
    var one = All()[which - 1]; var b = new byte[24]; Put(b, 0, -4); Put(b, 4, 24); one.head.CopyTo(b, 8); Put(b, 20, Array.IndexOf(Steps, to) - Math.Abs(one.low));
    return DisplayConfigSetDeviceInfo(b);
  }
  public static int Extend() { return SetDisplayConfig(0, IntPtr.Zero, 0, IntPtr.Zero, 0x84); }
}
'@
switch ($do) {
  'build' {
    git clone -q --depth 1 --filter=blob:none --sparse https://github.com/microsoft/Windows-driver-samples $at
    git -C $at sparse-checkout set video/IndirectDisplay
    $src = Join-Path $at 'video\IndirectDisplay'
    # 只要一块屏幕；Windows Server 2022 也算数
    (Get-Content "$src\IddSampleDriver\Driver.cpp" -Raw) -replace 'IDD_SAMPLE_MONITOR_COUNT = 3', 'IDD_SAMPLE_MONITOR_COUNT = 1' | Set-Content "$src\IddSampleDriver\Driver.cpp"
    (Get-Content "$src\IddSampleDriver\IddSampleDriver.inf" -Raw) -replace '10\.0\.\.\.22000', '10.0...19041' | Set-Content "$src\IddSampleDriver\IddSampleDriver.inf"
    $vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -find 'MSBuild\**\Bin\amd64\MSBuild.exe' | Select-Object -First 1
    & $vs "$src\IddSampleDriver.sln" /m /nologo /v:minimal /p:Configuration=Release /p:Platform=x64 /p:SpectreMitigation=false /p:Driver_SpectreMitigation=false
    if ($LASTEXITCODE) { exit 1 }
    $made = Get-ChildItem $src -Recurse -Include *.inf, *.cat, *.cer, IddSampleApp.exe, IddSampleDriver.dll | Where-Object FullName -match 'x64'
    $made.FullName
    foreach ($where in 'Root', 'TrustedPublisher') { $made | Where-Object Extension -eq .cer | Select-Object -First 1 | Import-Certificate -CertStoreLocation "Cert:\LocalMachine\$where" | Out-Null }
    pnputil /add-driver ($made | Where-Object Extension -eq .inf | Where-Object { Test-Path ($_.DirectoryName + '\*.cat') } | Select-Object -First 1).FullName /install
    Copy-Item ($made | Where-Object Name -eq IddSampleApp.exe | Select-Object -First 1).FullName "$at\screen.exe"
  }
  'add' {
    $had = [D]::All().Count
    Start-Process "$at\screen.exe" -WindowStyle Minimized
    foreach ($i in 1..40) { Start-Sleep -Milliseconds 500; [void][D]::Extend(); if ([D]::All().Count -gt $had) { break } }
  }
  'remove' { Get-Process screen | Stop-Process -Force; Start-Sleep 3 }
  'scale' { "改成 $b%：$([D]::Scale([int]$a, [int]$b))"; Start-Sleep 2 }
  'list' { [D]::All() | ForEach-Object { '{0},{1},{2},{3} {4}' -f $_.x, $_.y, $_.w, $_.h, ($_.scale / 100) } }
}
