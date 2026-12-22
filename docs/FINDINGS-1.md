# 第 1 步技术验证：直接连 EDITH 的大脑

> 第 2 步（Markdown、展开、选字、真的 Agent 树、选目录）见 `FINDINGS-2.md`，下面「还没做」里的一部分已经做了。

2026-12-18 做成走 edith-friday 网关的版本；12-22 按用户定的「精简」改成**直接连大脑**，网关那条路整个去掉。M1 16G（60 Hz，2× 缩放），release 构建。

```
本机：edith-spike ──stdin/stdout──> edith attach --stdio 目录 ──套接字──> edith run --idle（大脑）
远程：edith-spike ──stdin/stdout──> ssh 主机 edith attach --stdio 目录 ──套接字──> 那台的大脑
```

- **只有一条路**：起一个子进程，在它的标准输入 / 输出上说 EDITH 能力协议（edith 仓库 `docs/CAPABILITY-PROTOCOL.md`）。远程只是前面加上 ssh。
- **找大脑、起大脑、报令牌都在 `edith attach --stdio` 里**，客户端不碰登记文件、端口、令牌。没在跑就起一个（脱离客户端，闲 30 分钟自己退），所以关窗口、断网都不影响它干活。
- 一个窗口 = 一个目录 = 一个大脑。目录的算法同 Friday 网关（往上找 `.edith/`、到 git 根），所以和 Friday 用的是同一个大脑、同一批会话。
- 不接 Friday 的 friday-server（12-18 定），也不要 edith-friday。

结论：**可行，比走网关简单，流式流量小得多**。

## 和 Friday 同时用

`src/brain.rs` 的测试 `shares_a_brain_*` 起真的 `edith-friday --attach` 和这个客户端连同一个大脑，两种先后都测：

- 只有一个大脑；哪边说的话两边都看得到。
- 要批准的事两边都问，哪边先答算哪边的，另一边收掉。
- 关掉任何一边，另一边照常。
- **Friday 会话的系统提示一个字不变**：大脑会把连着的能力写进系统提示，界面一开一关前缀缓存就全作废。客户端按「只看事件」的身份连（不报 senses、没有动作），大脑不写这种。
- 从不动焦点（`sessions.focus`），每次都点名会话。
- 不带模型 / 思考 / 权限模式：从这里发的那一轮用大脑的默认，不改 Friday 里这段会话的设置。所以 Friday 里设成「自动」的会话，从这里发话仍会问要不要批准。

## 测试环境

- **数据**：`tools/make_home.py` 造一个隔离的 `EDITH_HOME`（`data/edith-home`），不动 `~/.edith`：1 段长会话（21 篇 `qt/docs`，63 万字）+ 30 段短会话。
- **假模型**：`tools/fake_model.py`，每秒 90 字；带「短」回 200 字，带「长」回 1.2 万字，其余 3000 字。
- **端到端测试**（不开窗口，要 edith 仓库的假模型、两边的 release 构建）：`cargo test --release -- --include-ignored`，不到 1 秒。

## 做了什么

- **连接**（`src/proto.rs`）：子进程标准输入 / 输出，一行一条 JSON-RPC；读线程解析好用 `EventLoopProxy` 唤醒界面，界面不轮询。
- **大脑的状态**（`src/brain.rs`，不管界面，能单独测）：
  - 打开会话 = 存档的历史（`sessions.get`，发给模型的格式，这里合成一轮一条、去掉给模型看的附注）+ 正在干的这一轮（事件一点点拼）。
  - 中途才打开的，先从当时开始显示，做完后重新取一次补全。
  - 发话用 `interject`：闲着就开始，在干就补充进去。发不出去的话还给输入框。
- **界面**（`src/main.rs`）：
  - 会话列表：在干的标蓝点，等批准的标橙点。标题栏右边「停下」（Esc 也行）。
  - 要批准的事显示在输入框上面：允许 / 这个会话里都行 / 拒绝。
  - 断了自己重连（1、2、4……32 秒，最多 8 次）；一开始就连不上的，把原因写在中间，点左下角再连。
- **增量更新**（`src/chat.rs`）：按行比较前缀，只重建第一处不同往后的；一批事件只重画一次。
- **后台排版**（`src/shaper.rs`）：
  - 一个后台线程，带自己的 `FontSystem`。字体库是克隆过去的，字体 id 一致，排出来的字形和主线程完全相同（测试 `cloned_db_shapes_the_same`）。
  - 看得见的段先排。滚动时按方向预排前后各 8 段，过时的任务会被丢掉。
  - 主线程拿不到排好的结果时最多等 8 ms，还没有就先画占位条，排好后替换，锚点不动。
  - 正在流式写的段留在主线程排，只排改了的行。

## 数字

打开长会话（42 条消息、63 万字，回复约 1.1 MB）：本机 **61–84 ms** 画面全部排好，其中等回复 31–54 ms、建段 2–3 ms。12-18 走网关时是 49 ms，多出来的都在等回复上，原因没细查。

帧耗时（ms，CPU 从帧开始到提交，每项 500 帧，帧间隔都是 16.67）：

| 压测 | p95 | 最大 | 超 16 ms 帧 | 占位帧 | 走网关时 |
|---|---|---|---|---|---|
| 快滚：每帧 1/3 屏 | 6.8 | 14.7 | 0 | 0 | p95 7.4，最大 13.1 |
| 正常滚：每帧 40 像素 | 3.7 | 31.6 | 1 | 0 | p95 3.8，最大 30.7 |
| 每帧跳到随机位置（最坏情况） | 9.4 | 14.9 | 1 | 7 | p95 10.2，最大 15.6 |
| 拖分栏宽度 | 2.6 | 2.9 | 0 | 0 | p95 2.5，最大 3.1 |
| 流式回复：每秒 90 字，3000 字 | 2.7 | 28.6 | 1 / 2166 | 0 | p95 2.3，最大 28.3 |

- **流式流量**：3000 字约 100 KB（512 个事件），随长度线性增长。走网关时每个事件发整条消息，1.2 万字要 22 MB。
- 后台排一段平均 1.3–4 ms，主线程不再承担。
- 剩下的慢帧（12–32 ms）全部出在 glyphon 准备文字。新出现的字（大号标题字、没见过的汉字）要第一次栅格化进图集；`EDITH_DEBUGCHAT=1` 会打出每个慢帧的分项耗时，已经核实是这一项。

## 发现的问题

1. **存档里没有的，重新打开就看不到**：工具改文件的增删行数、「收到补充」这类说明、出错 / 被停下的那行，只在事件里有。要保留得让大脑存。
2. **新字的栅格化会卡一帧**（12–32 ms）。可以在启动后到后台预热常用汉字，3500 字、两三个字号；也可以自己管理图集，把栅格化挪到后台。glyphon 本身不支持后者。
3. **cosmic-text 0.19 的坑：新加的行不排**。直接往 `buffer.lines` 里加行时，如果宽度没变，`shape_until_scroll` 不排新行。原因是新行的缓存状态是 `Empty`，不算失效，缓冲区也没有脏标记。表现是流式写的那段高度一直停在一行，内容画到了框外。
   - 修法：`chat::mark_dirty` 把滚动位置来回挪一下，只打脏标记，已经排好的行不受影响。测试 `growing_buffer`。
4. **等宽字体里的中文看不见**。`Family::Monospace` 遇到中文会回退到 `GB18030Bitmap`（没有轮廓）或日文字形，表格和代码里的中文显示成空白。
   - 修法：写明 `Family::Name("Menlo")`，中文就会回退到苹方。截图 `shots/s1-table.png`。
5. **EDITH 按工作目录找会话**，存在 `projects/<可读名>-<SHA-256 前 8 位>` 下。造数据时要用同样的算法；工作目录不在 git 仓库里时要放一个 `.edith/`。否则大脑会往上找到外层仓库，发话时报「没有会话」。
6. **大脑原有的毛病**（已在 edith 修）：等批准时按停下，会多问一遍，新的待确认和收掉它的通知抢着发，界面上可能留一张作废的。Friday 也会碰到。
7. **`--stdio` 要写在 `attach` 前面**（`edith --stdio attach 目录`）：老版本的 edith 不认识时会报错；写在后面会被它当成一句话发给正在跑的大脑。

## 还没做

- **交互**：切换分支、编辑重发、提问卡片、附件、选模型 / 思考 / 权限模式、展开工具和思考、选字复制。Agent 树还是回放数据，没接真的 `agent` 事件（现在只有一行状态）。
- **Markdown**：标题、列表、代码只是行样式，还没有真正解析。
- **分页**：一次拿整段会话。63 万字 1.1 MB，慢网络会久。
- **远程**：只用 ssh localhost 测过。那台要先装好带 `--stdio` 的 edith（默认找 `~/.edith/bin/edith`），不会自动装、自动升级。Windows 远程要用 `--edith` 指路径，没测。
- **极小的空档**：这个客户端和 Friday 网关在同一瞬间都发现没有大脑时，可能各起一个（几个这种客户端之间有锁，网关没用这把锁）。那样两边看不到对方正在干的那一轮，关掉重开就好。

## 截图

- `shots/s1-approve.png`：等批准一条命令，侧边栏橙点。
- `shots/s1-stream.png`（12-18）：正在流式回复，侧边栏有蓝点；代码块用 Menlo，中文回退到苹方。
- `shots/s1-new.png`：新对话里发一句，左边列表立刻出现这段会话。
- `shots/s1-table.png`：会话开头，等宽表格里的中文。

## 怎么跑

```bash
python3 tools/make_home.py data/edith-home "/Volumes/My Disk/agent/qt/docs" 18931 data/work
python3 tools/fake_model.py 18931 "/Volumes/My Disk/agent/qt/docs" 90 &   # 第三个参数是每秒字数
T="data/work --edith ../edith/target/release/edith --home $PWD/data/edith-home"
cargo run --release -- $T                                   # 左边选会话，下面说话；⌘N 新对话，Esc 停下
cargo run --release -- $T --open "63 万字" --bench scroll   # open / scroll / scrollslow / jump / resize / stream，打印一行 JSON
cargo run --release -- $T --open "63 万字" --at 0 --shot out/a.png --quit-after 4
cargo run --release -- $T --send "短：你好"                 # 不带 --open：新对话里发
cargo run --release -- $T --send "…" --click 506,801,3      # 第 3 秒点一下（和真的点击走同一个入口）
cargo run --release -- ~/某个项目                           # 真的用：~/.edith/bin/edith（没有就找 PATH 里的）和 ~/.edith
cargo run --release -- "~/某个项目" --ssh 主机              # 远程
cargo run --release -- $T --replay --panel 3d               # 加上第 0 步的 Agent 树面板
```

- 测完按 `data/edith-home/instances/*.json` 里的 pid 停掉大脑（或等它闲 30 分钟自己退）。
- 调试开关：
  - `EDITH_TRACE=1` 打印收发的每一行，截到 300 字；`EDITH_TRACE=full` 打印整行。
  - `EDITH_DEBUGCHAT=1` 打印慢帧分项、事件处理时间和最后几段的状态。
