# 打 Windows 包。用法：tools/package.ps1 v0.1.5。出 dist/EDITH-<标签>-windows-x64.zip（解开就能用，自动更新原地换），里面带一份 edith
param([Parameter(Mandatory)][ValidatePattern('^v\d+(\.\d+)*$')][string]$Tag)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Set-Location (Join-Path $PSScriptRoot '..')
$key = 'windows-x64'
$name = "EDITH-$Tag-$key"
$work = 'dist/work'
Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force "$work/$name" | Out-Null
$env:EDITH_DESKTOP_TAG = $Tag
cargo build --locked --release
if ($LASTEXITCODE -ne 0) { exit 1 }
$from = 'https://github.com/integemjack/edith/releases'
Invoke-WebRequest "$from/latest/download/SHA256SUMS" -OutFile "$work/SUMS"
$line = Get-Content "$work/SUMS" | Where-Object { $_ -match "^([0-9a-f]{64})\s+\*?(edith-(v[\d.]+)-$key\.zip)$" } | Select-Object -First 1
if (-not $line -or $line -notmatch "^([0-9a-f]{64})\s+\*?(edith-(v[\d.]+)-$key\.zip)$") { throw "最新的 edith 发布里没有 $key 的包" }
$sha, $file, $brain = $Matches[1], $Matches[2], $Matches[3]
Invoke-WebRequest "$from/download/$brain/$file" -OutFile "$work/$file"
if ((Get-FileHash "$work/$file" -Algorithm SHA256).Hash -ne $sha) { throw 'edith 的包校验不对' }
Expand-Archive "$work/$file" "$work/brain"
Copy-Item (Get-ChildItem "$work/brain" -Recurse -Filter edith.exe | Select-Object -First 1).FullName "$work/$name/"
Copy-Item target/release/edith-desktop.exe "$work/$name/"
Set-Content -Encoding ascii "$work/$name/edith.version" $brain
Compress-Archive -Force "$work/$name" "dist/$name.zip"
Remove-Item -Recurse -Force $work
Get-Item "dist/$name.zip"
