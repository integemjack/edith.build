# 打 Windows 包。用法：tools/package.ps1 v0.1.5 [目标平台三元组]。里面带一份 edith，出两个：
#   dist/EDITH-<标签>-<平台>-setup.exe  安装程序（外壳在 setup/，窗口和装的步骤在 src/setup/windows.rs）
#   dist/EDITH-<标签>-<平台>.zip        自动更新用的，解开也能直接跑
param([Parameter(Mandatory)][ValidatePattern('^v\d+(\.\d+)*$')][string]$Tag, [string]$Target = 'x86_64-pc-windows-msvc')
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Set-Location (Join-Path $PSScriptRoot '..')
$key = @{ 'x86_64-pc-windows-msvc' = 'windows-x64'; 'i686-pc-windows-msvc' = 'windows-x86'; 'aarch64-pc-windows-msvc' = 'windows-arm64' }[$Target]
if (-not $key) { throw "不会打 $Target 的包" }
$name = "EDITH-$Tag-$key"
$work = 'dist/work'
Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force "$work/$name" | Out-Null
$env:EDITH_DESKTOP_TAG = $Tag
cargo build --workspace --locked --release --target $Target
if ($LASTEXITCODE -ne 0) { exit 1 }
$program = "target/$Target/release/edith-desktop.exe"
# 跑一下看是不是这一版（自动更新换上之前也这么看）
if ("$(& $program --version | Out-String)".Trim() -ne $Tag) { throw "编出来的跑不起来，或者不是 $Tag" }
$from = 'https://github.com/integemjack/edith/releases'
# edith 正好在换新版：刚看到的那一版转眼就删了，等一会儿从头再取
for ($n = 1; ; $n++) {
    try {
        Invoke-WebRequest "$from/latest/download/SHA256SUMS" -OutFile "$work/SUMS"
        $line = Get-Content "$work/SUMS" | Where-Object { $_ -match "^([0-9a-f]{64})\s+\*?(edith-(v[\d.]+)-$key\.zip)$" } | Select-Object -First 1
        if (-not $line -or $line -notmatch "^([0-9a-f]{64})\s+\*?(edith-(v[\d.]+)-$key\.zip)$") { throw "最新的 edith 发布里没有 $key 的包" }
        $sha, $file, $brain = $Matches[1], $Matches[2], $Matches[3]
        Invoke-WebRequest "$from/download/$brain/$file" -OutFile "$work/$file"
        if ((Get-FileHash "$work/$file" -Algorithm SHA256).Hash -ne $sha) { throw 'edith 的包校验不对' }
        break
    } catch {
        if ($n -ge 6) { throw }
        Write-Host "没取到，再试：$_"
        Start-Sleep 20
    }
}
Expand-Archive "$work/$file" "$work/brain"
Copy-Item (Get-ChildItem "$work/brain" -Recurse -Filter edith.exe | Select-Object -First 1).FullName "$work/$name/"
Copy-Item $program "$work/$name/"
Set-Content -Encoding ascii "$work/$name/edith.version" $brain
Compress-Archive -Force "$work/$name" "dist/$name.zip"
# 起窗口程序不会等它：这样起才等得到
$go = { param($file, $say) $why = [IO.Path]::GetTempFileName(); $p = Start-Process $file $say -PassThru -RedirectStandardError $why; if (-not $p.WaitForExit(180000)) { throw "$file 一直没完" }; if ($p.ExitCode -ne 0) { throw "$file $say 说 $($p.ExitCode)：$(Get-Content -Raw -Encoding utf8 $why)" } }
$setup = Join-Path (Resolve-Path dist) "$name-setup.exe"
& $go (Resolve-Path "target/$Target/release/edith-setup.exe").Path "--pack `"$(Resolve-Path "$work/$name")`" `"$setup`""
# 在一次性的机器上真装一遍、跑一下、再卸掉
if ($env:CI) {
    $to = Join-Path ([IO.Path]::GetTempPath()) '装在 这里'
    $reg = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\EDITH-Desktop_is1'
    # 先装在别处，旁边放一个别人的文件：换了地方装，只收走我们自己的
    $old = Join-Path ([IO.Path]::GetTempPath()) '原来 那里'
    & $go $setup "/S `"/D=$old`""
    Set-Content "$old/别人的.txt" '1'
    & $go $setup "/S `"/D=$to`""
    if ("$((Get-ChildItem -Force $old).Name)" -ne '别人的.txt') { throw "换了地方，原来那里收得不对：$((Get-ChildItem -Force $old).Name)" }
    Remove-Item -Recurse $old
    if ("$(& "$to/edith-desktop.exe" --version | Out-String)".Trim() -ne $Tag) { throw '装出来的跑不起来，或者不是这一版' }
    $said = Get-ItemProperty $reg
    if ($said.DisplayVersion -ne $Tag.Substring(1) -or $said.InstallLocation -ne $to) { throw "登记的不对：$said" }
    & $go "$to/edith-desktop.exe" '--uninstall /S'
    for ($i = 0; (Test-Path $to) -and $i -lt 20; $i++) { Start-Sleep 1 } # 它最后删自己，要一会儿
    if (Test-Path $to) { throw "没卸干净：$((Get-ChildItem $to).Name)" }
    if (Test-Path $reg) { throw '「已安装的应用」里还有' }
    # 给所有人装：原来只给自己装的那份收走
    $all = if ($key -eq 'windows-x86') { 'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\EDITH-Desktop_is1', "${env:ProgramFiles(x86)}\EDITH" } else { 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\EDITH-Desktop_is1', "$env:ProgramFiles\EDITH" }
    & $go $setup "/S `"/D=$to`""
    & $go $setup '/S /ALLUSERS'
    if ((Test-Path $to) -or (Test-Path $reg)) { throw '给所有人装了，只给自己装的那份还在' }
    if ("$(& "$($all[1])/edith-desktop.exe" --version | Out-String)".Trim() -ne $Tag) { throw '给所有人装的跑不起来，或者不是这一版' }
    if ((Get-ItemProperty $all[0]).InstallLocation -ne $all[1]) { throw "登记的不对：$(Get-ItemProperty $all[0])" }
    if (-not (Test-Path "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\EDITH.lnk")) { throw '公用的开始菜单里没有' }
    & $go "$($all[1])/edith-desktop.exe" '--uninstall /S'
    for ($i = 0; (Test-Path $all[1]) -and $i -lt 20; $i++) { Start-Sleep 1 }
    if ((Test-Path $all[1]) -or (Test-Path $all[0])) { throw '给所有人装的没卸干净' }
}
Remove-Item -Recurse -Force $work
Get-Item "dist/$name*"
