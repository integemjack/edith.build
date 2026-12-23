# 第 64 步：用 SChat App 扫码接入（2026-12-23）

设置 › 助手 › 加 SChat：填服务器，点「扫码接入」。

- 用 SChat App 扫、在手机上同意，后面它自己做：建机器人、和你互为好友、换上 EDITH 的头像、把你绑成主人，连上后先跟你打个招呼。
- 只为这一次登录，成没成都退出，不在你的账号里留设备；你的登录凭证只在那台机器的内存里。
- 点「不扫了」、走开就停；已经同意了的会做完，不留没人用的机器人。过期、没同意、连不上、服务器不支持都写明，能再扫一次。
- 自己填 token 的还在下面。
- 地址没写 `https://` 的按 `http://` 连（同 Friday），登录凭证是明文走的，外网的服务器要写全。

改动：

- edith-friday：`assistant.channels.scan {server}` / `assistant.channels.scan.cancel`，进展是 `assistant.channels.scan` 通知 `{stage, text, qr}`。Friday 是在桌面端跑这一套，这里放在常驻的那份，客户端只画码，远程也一样。预先绑好主人的渠道第一次连上时打招呼（Friday 连 EDITH 扫码接入的也有了）。旧的没有这个，点了会说太旧。
- 客户端：`src/qr.rs` 是自己写的二维码编码（版本 1–10、纠错 M），没加依赖；和 Friday 测试里 Python qrcode 库生成的 10 份逐格一样。

试过（真窗口、真的 edith-friday、Friday 的假 SChat 服务）：从头走通；截图里的码 OpenCV 解得出来；不扫了、走开之后再同意不会建机器人；连不上。没试：真的 SChat 服务器和手机、自签证书、远程。

## 和 Friday 比还差的

以前列的都做完了。
