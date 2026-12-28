# EDITH 桌面端

Rust + wgpu 写的客户端（macOS、Windows、Linux），只接 [EDITH](https://github.com/integemjack/edith)：本机起 `edith --stdio attach 目录`，远程前面加一段 `ssh 主机`。没装 edith 的机器会自动装。

![会话和设置](docs/window.png)

## 装

到 [Releases](https://github.com/integemjack/edith.build/releases/latest) 下自己平台的安装包。里面带着 EDITH，有新版本自己下好，在会话列表下面点一下就换。

| 系统 | 下哪个 | 怎么装、怎么卸 |
|---|---|---|
| macOS 12 起 | `.dmg` | 双击里面的 EDITH，选「移到「应用程序」并打开」，或者只运行这一次；卸就拖进废纸篓 |
| Windows 10 起 | `-setup.exe` | 双击，点「立即安装」；只给自己装，不要管理员。勾上「给这台电脑上所有人装」就装进 Program Files，装和更新时系统会问管理员。在「设置 › 应用」里卸 |
| Debian、Ubuntu、统信、deepin | `.deb` | 双击，或者 `sudo apt install ./文件名`；`sudo apt remove edith-desktop` 卸。更新时系统会问密码 |
| Fedora、RHEL 8 起、openEuler、openSUSE | `.rpm` | 双击，或者 `sudo dnf install ./文件名`（openSUSE：`sudo zypper install --allow-unsigned-rpm ./文件名`）；`sudo dnf remove edith-desktop` 卸。更新时系统会问密码 |
| 别的 Linux | `.tar.gz` | 解开跑 `./install.sh`，装在家目录里；`./install.sh --remove` 卸 |

macOS 的包签了名、苹果公证过，直接打开就行。Windows 的安装包没有签名，头一次打开系统会拦：点「更多信息 › 仍要运行」。

卸了以后会话、设置和 EDITH 自己都留着（家目录里的 `.edith`），不要了就把它删掉。

## 自己编

```bash
cargo run --release -- ~/code/shop          # 开一个目录
cargo run --release -- root@host:/srv/shop  # 开远程的
cargo test --release -- --include-ignored   # 全部测试（要旁边有编好的 ../edith）
tools/package.sh v0.1.5                     # 打安装包；Windows 用 tools/package.ps1，先下好大脑（见它开头）
```

## 代码在哪

每个文件头一行写着它管什么。先看这几个：

| 文件 | 管什么 |
|---|---|
| `src/main.rs` | 窗口、鼠标键盘、一帧怎么画 |
| `src/proto.rs`、`src/brain.rs` | 和大脑的连接；会话、正在干的、要批准的 |
| `src/chat.rs`、`src/doc.rs`、`src/shaper.rs` | 长对话：切段、Markdown、后台排版 |
| `src/aide.rs` | 助手，和它住的 edith-friday |
| `src/side.rs` | 会话栏：分组、排序、搜索、改别的目录里的会话 |
| `src/machines.rs`、`src/start.rs`、`src/folders.rs` | 在哪台机器、哪个目录：左下角和左上角的菜单，加远程机器，选远程目录，空会话 |
| `src/here.rs` | 说过话的会话，输入框下面那个目录的菜单：打开、复制、另外加目录、开系统的终端；Windows 上打开东西 |
| `src/settings.rs`、`src/toolbox.rs`、`src/servers.rs` | 设置的几组几页；自带的工具按类收着；MCP 服务的列表和详情 |
| `src/roster.rs` | 智能体卡片的列表：按轮排、点开看一个 |
| `src/agents.rs`、`src/scene3d.rs` | Agent 树的 2D 缩放图和 3D 总览 |
| `src/look.rs` | 配色。颜色只从这里取 |

## 测试用的开关

`--config 目录`、`--home 目录` 换成隔离的配置和 `EDITH_HOME`；`--shot 图.png --quit-after 秒` 截图后退出；`--click x,y,秒`、`--right x,y,秒`（右键）、`--type "秒,字"`、`--drag`、`--roll` 模拟操作；`--bench scroll|scrollslow|jump|resize|stream` 量帧耗时。环境变量 `EDITH_OPEN`、`EDITH_SSH`、`EDITH_MIC` 换掉打开程序、ssh、麦克风，`EDITH_NO_CLIPBOARD=1` 不碰剪贴板（复制的只在这个程序里能粘）。

推到 `look` 分支：在 GitHub 的真 Windows 和 GNOME 上把窗口开起来走一遍（`tools/look.py`、`look_steps.py`），再真的装一遍、自动更新一次、卸掉（`tools/install_look.py`），截图在那一轮的附件里。

每一步做了什么、怎么试的、没试什么：`docs/FINDINGS-*.md`。里面提到的截图只在开发的机器上。

## 许可

MIT 或 Apache-2.0，随你选。
