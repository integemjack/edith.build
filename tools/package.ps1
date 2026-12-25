# 打 Windows 包。用法：tools/package.ps1 v0.1.5 [目标平台三元组]。里面带一份 edith，出两个：
#   dist/EDITH-<标签>-<平台>-setup.exe  安装程序（tools/setup.iss，要 Inno Setup 6.7；GitHub 的机器上有）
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
cargo build --locked --release --target $Target
if ($LASTEXITCODE -ne 0) { exit 1 }
$program = "target/$Target/release/edith-desktop.exe"
# 跑一下看是不是这一版（自动更新换上之前也这么看）
if ("$(& $program --version | Out-String)".Trim() -ne $Tag) { throw "编出来的跑不起来，或者不是 $Tag" }
$from = 'https://github.com/integemjack/edith/releases'
Invoke-WebRequest "$from/latest/download/SHA256SUMS" -OutFile "$work/SUMS"
$line = Get-Content "$work/SUMS" | Where-Object { $_ -match "^([0-9a-f]{64})\s+\*?(edith-(v[\d.]+)-$key\.zip)$" } | Select-Object -First 1
if (-not $line -or $line -notmatch "^([0-9a-f]{64})\s+\*?(edith-(v[\d.]+)-$key\.zip)$") { throw "最新的 edith 发布里没有 $key 的包" }
$sha, $file, $brain = $Matches[1], $Matches[2], $Matches[3]
Invoke-WebRequest "$from/download/$brain/$file" -OutFile "$work/$file"
if ((Get-FileHash "$work/$file" -Algorithm SHA256).Hash -ne $sha) { throw 'edith 的包校验不对' }
Expand-Archive "$work/$file" "$work/brain"
Copy-Item (Get-ChildItem "$work/brain" -Recurse -Filter edith.exe | Select-Object -First 1).FullName "$work/$name/"
Copy-Item $program "$work/$name/"
Set-Content -Encoding ascii "$work/$name/edith.version" $brain
Compress-Archive -Force "$work/$name" "dist/$name.zip"
$iscc = @((Get-Command iscc -ErrorAction SilentlyContinue).Source, "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe") | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $iscc) { throw '没有 Inno Setup 6（https://jrsoftware.org/isinfo.php）' }
& $iscc /Qp "/DTag=$Tag" "/DArch=$($key.Substring(8))" "/DFrom=$(Resolve-Path "$work/$name")" "/DOut=$(Resolve-Path dist)" "/DName=$name-setup" tools/setup.iss
if ($LASTEXITCODE -ne 0) { exit 1 }
# 在一次性的机器上真装一遍、跑一下、再卸掉
if ($env:CI) {
    $to = Join-Path ([IO.Path]::GetTempPath()) '装在 这里'
    $go = { param($file, $say) $p = Start-Process $file $say -PassThru; if (-not $p.WaitForExit(180000)) { throw "$file 一直没完" }; if ($p.ExitCode -ne 0) { throw "$file 说 $($p.ExitCode)" } }
    & $go (Resolve-Path "dist/$name-setup.exe").Path "/VERYSILENT /SUPPRESSMSGBOXES /DIR=`"$to`""
    if ("$(& "$to/edith-desktop.exe" --version | Out-String)".Trim() -ne $Tag) { throw '装出来的跑不起来，或者不是这一版' }
    & $go "$to/unins000.exe" '/VERYSILENT /SUPPRESSMSGBOXES'
    for ($i = 0; (Test-Path $to) -and $i -lt 20; $i++) { Start-Sleep 1 } # 它最后删自己，要一会儿
    if (Test-Path $to) { throw "没卸干净：$((Get-ChildItem $to).Name)" }
}
Remove-Item -Recurse -Force $work
Get-Item "dist/$name*"
