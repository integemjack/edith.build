# 第 1 步技术验证：接远程协议

2026-12-18，M1 16G（60 Hz，2× 缩放），release 构建。

**只接 EDITH，不接 Friday 的 friday-server**（用户 12-18 定）。客户端经 EDITH 的 edith-friday 网关连接，说的是 `qt/docs/REMOTE.md` 那套协议；hello 回的 `server` 里没有 `edith` 字段就不连，底部显示「连上的不是 EDITH」。

结论：**这样做纯协议客户端可行**。连上 EDITH 大脑后，以下功能都能用，各项压测里没有占位帧（跳转压测除外，是故意测最坏情况）：

- 会话列表；
- 打开 68 万字的长会话；
- 流式回复；
- 新建对话；
- 经 ssh 连接。

第 0 步要求把首次排版挪到后台，这一步已经做完：快滚不再掉帧。剩下的慢帧都出在 glyphon 给新出现的字做栅格化。

## 测试环境

```
edith-spike ──stdin/stdout──> edith-friday --attach ──> edith run（大脑）──> tools/fake_model.py
             （或 ssh 主机 ~/.edith/bin/edith-friday --attach）
```

- **服务端**：本机 `edith.tools` 的网关 `edith-friday`（12-18 重新编译）和 EDITH 0.14.0。
- **数据**：用 `tools/make_home.py` 造了一个隔离的 `EDITH_HOME`（`data/edith-home`），不动 `~/.edith`。
  - 1 段长会话：21 篇 `qt/docs`，每篇是「讲讲 X → read_file → 全文」，开始时 63 万字，测试中加长到 68 万字。
  - 30 段短会话。
- **假模型**：`tools/fake_model.py`，OpenAI 兼容 SSE。
  - 先输出思考，再按每秒 90 字吐文档内容；压测时调到每秒 900 字。
  - 用户的话里带「短」回 200 字，带「长」回 1.2 万字，其余回 3000 字。

## 做了什么

- **连接**（`src/proto.rs`）：
  - 子进程的 stdin / stdout 上收发 JSON-RPC，一行一条。
  - 读线程解析好以后，用 `EventLoopProxy` 唤醒界面，界面不轮询。
  - 本机直接起网关。`--ssh 主机` 时跑 `ssh -T 主机 <--remote-cmd>`，默认是 `exec "$HOME/.edith/bin/edith-friday" --attach`，也就是 Friday 连远程 EDITH 时装的位置（`RemoteEdith.swift`）。
- **会话数据**（`src/remote.rs`）：
  - 会话摘要和会话树：沿 `selectedChildren` 走出当前分支，没选的取最后一个孩子。
  - 消息转成显示行：文字照原样；思考显示成「思考 · N 字」；工具显示成「名字 · 标题 · 状态 · N 步」。
- **界面**（`src/main.rs`）：
  - 左边是会话列表：标题、目录、多久之前；正在回复的会话标蓝点。顶上有「新对话」，底部显示连接状态。
  - 中间是打开的会话：标题栏显示标题，回复时显示「正在回复…」。下面是输入框。
  - `--replay` 时右边仍是第 0 步的 Agent 树回放面板。
- **增量更新**（`src/chat.rs`）：
  - `message` 事件只换这一条消息。按行比较前缀，只重建从第一处不同那行往后的部分。
  - `conversation` 事件按 id 比出哪些消息变了，当前分支的公共前缀保留，后面的重建。
  - 新对话先在本地建一个空会话，第一次发话时走 `conversation.create` → `subscribe` → `runner.submit`。
- **后台排版**（`src/shaper.rs`）：
  - 一个后台线程，带自己的 `FontSystem`。字体库是克隆过去的，字体 id 一致，排出来的字形和主线程完全相同（测试 `cloned_db_shapes_the_same`）。
  - 看得见的段先排。滚动时按方向预排前后各 8 段，过时的任务会被丢掉。
  - 主线程拿不到排好的结果时最多等 8 ms，还没有就先画占位条，排好后替换，锚点不动。
  - 正在流式写的段留在主线程排，只排改了的行。

## 数字

打开长会话：70 条消息、332 段、68 万字，回复约 1.2 MB。

| | 本机子进程 | ssh localhost |
|---|---|---|
| `subscribe` 回复 | 15 ms | 16 ms |
| 建段 | 2.8 ms | 3.0 ms |
| 发出请求到画面全部排好 | **49 ms** | 50 ms |

帧耗时（ms，CPU 从帧开始到提交，不含等待 drawable；帧间隔中位数都是 16.67）：

| 压测 | p50 | p95 | 最大 | 超 16 ms 帧 | 占位帧 | 第 0 步（同步排版） |
|---|---|---|---|---|---|---|
| 快滚：每帧 1/3 屏，约 1.7 万像素/秒 | 4.2 | 7.4 | 13.1 | 0 / 598 | 0 | p95 9.6，最大 41.7，22 帧超 |
| 正常滚：每帧 40 像素，约 2400 像素/秒 | 2.5 | 3.8 | 30.7 | 1 / 598 | 0 | — |
| 每帧跳到随机位置（最坏情况） | 5.8 | 10.2 | 15.6 | 1 / 298 | 9 | p95 18.0，21 帧超 |
| 拖分栏宽度 | 2.0 | 2.5 | 3.1 | 0 / 598 | 0 | 相同 |
| 流式回复：经网关和大脑，每秒 90 字，1.2 万字 | 1.5 | 2.3 | 28.3 | 3 / 9996 | 0 | — |

- 后台排一段平均 1.3–4 ms，主线程不再承担。
- 剩下的慢帧（12–32 ms）全部出在 glyphon 准备文字。新出现的字（大号标题字、没见过的汉字）要第一次栅格化进图集；`EDITH_DEBUGCHAT=1` 会打出每个慢帧的分项耗时，已经核实是这一项。

## 发现的问题

1. **网关不支持 `messagePatch`**。每个 `message` 事件都发整条消息，所以一条 1.2 万字的回复要收 1550 个事件、**共 22 MB**，总量随回复长度平方增长。解码在读线程里做，界面不卡，但慢网络会拖慢。
   - 要网关支持 `messagePatch`（REMOTE.md §5 已经定义），客户端同时实现补丁合并。
2. **新字的栅格化会卡一帧**（12–32 ms）。可以在启动后到后台预热常用汉字，3500 字、两三个字号；也可以自己管理图集，把栅格化挪到后台。glyphon 本身不支持后者。
3. **cosmic-text 0.19 的坑：新加的行不排**。直接往 `buffer.lines` 里加行时，如果宽度没变，`shape_until_scroll` 不排新行。原因是新行的缓存状态是 `Empty`，不算失效，缓冲区也没有脏标记。表现是流式写的那段高度一直停在一行，内容画到了框外。
   - 修法：`chat::mark_dirty` 把滚动位置来回挪一下，只打脏标记，已经排好的行不受影响。测试 `growing_buffer`。
4. **等宽字体里的中文看不见**。`Family::Monospace` 遇到中文会回退到 `GB18030Bitmap`（没有轮廓）或日文字形，表格和代码里的中文显示成空白。
   - 修法：写明 `Family::Name("Menlo")`，中文就会回退到苹方。截图 `shots/s1-table.png`。
5. **EDITH 按工作目录找会话**，存在 `projects/<可读名>-<SHA-256 前 8 位>` 下。造数据时要用同样的算法；工作目录不在 git 仓库里时要放一个 `.edith/`。否则大脑会往上找到外层仓库，发话时报「没有会话」。
6. 网关在 hello 里报的 `server.version` 是 0.0.0，EDITH 的版本在 `server.edith` 里。客户端按后者显示。

## 还没做

- **交互**：切换分支、编辑重发、停止、批准和提问卡片、附件、展开工具和思考、选字复制。
- **Markdown**：现在标题、列表、代码只是行样式，还没有真正解析。
- **分页**：服务端不报 `conversationPaging`，现在一次拿整段会话。68 万字是 1.2 MB，本机 15 ms 就能拿到，远程慢网络会更久。网关应该补上分页（REMOTE.md §5「分批加载」）。
- **重连**：断线后只显示原因，不会自动重连。
- **远程 EDITH**：ssh 只用 ssh localhost 测过（`--remote-cmd` 指本机网关），还没连过真的装了 `~/.edith/bin` 的远程机器。

## 截图

- `shots/s1-stream.png`：正在流式回复。侧边栏有蓝点，标题栏显示「正在回复…」；代码块用 Menlo，中文回退到苹方。
- `shots/s1-new.png`：新对话里发一句，左边列表立刻出现这段会话。
- `shots/s1-table.png`：会话开头，等宽表格里的中文。

## 怎么跑

```bash
python3 tools/make_home.py data/edith-home "/Volumes/My Disk/agent/qt/docs" 18931 data/work
python3 tools/fake_model.py 18931 "/Volumes/My Disk/agent/qt/docs" 90 &   # 第三个参数是每秒字数
cargo run --release                                      # 本机 EDITH 网关：左边选会话，下面说话；⌘N 新对话
cargo run --release -- --open "63 万字" --bench scroll   # open / scroll / scrollslow / jump / resize / stream，打印一行 JSON
cargo run --release -- --open "63 万字" --at 0 --shot out/a.png --quit-after 4
cargo run --release -- --send "短：你好"                 # 不带 --open：新对话里发
cargo run --release -- --ssh 主机                        # 远程 ~/.edith/bin/edith-friday --attach；--remote-cmd 换命令
cargo run --release -- --replay --panel 3d              # 加上第 0 步的 Agent 树面板
```

- 网关和大脑默认取 `edith.tools` / `edith` 本地克隆里的 release 构建，可以用 `--attach`、`--home` 换。
- 调试开关：
  - `EDITH_TRACE=1` 打印收发的每一行，截到 300 字；`EDITH_TRACE=full` 打印整行。
  - `EDITH_DEBUGCHAT=1` 打印慢帧分项、事件处理时间和最后几段的状态。
