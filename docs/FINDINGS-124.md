# 第 124 步：电脑重启后，定时任务也照常到点

第 123 步留的口子：没有东西开机自己起来，重启后没人打开 EDITH，到点就不做。

## 改了什么
- 设置 › 智能体 › 定时任务，右边一个开关「电脑重启后也照常到点」，默认关。连着远程时管的是远程那台。
- 开着时，开机后台起 `edith-friday serve`（定时任务和助手住的那份），没有窗口。助手开着的，聊天工具也接着找得到它。没有定时任务、助手也关着时，它闲半小时自己退。
- 写在哪：Mac 是 `~/Library/LaunchAgents/com.integem.edith.plist`；Linux 是 crontab 的 `@reboot` 一行（没有 crontab 的桌面写 `~/.config/autostart/edith.desktop`）；Windows 是注册表里当前用户的 Run。关了就删掉，crontab 里别人的行不动；读不出 crontab 时不写，免得冲掉。
- 开机时的环境几乎是空的，找不到 git、node 这些：打开开关时把当时的 PATH、SHELL、LANG、EDITH_HOME 一起写进去。
- 旧的助手程序没有这个本事，不画开关。

## 真跑过的
- 点开开关，全部杀掉，在几乎空的环境里照开机项的命令起来，没开窗口：到点做完了，出了回执，做成的一次性任务从列表里删了。
- 自动测试：Mac 用假家目录走一遍开、起来、关；Linux 的 crontab 那行只测了写出来的样子（这套测试在 Linux 上也会跑，用假的 crontab）。
- 没有真的重启电脑，也没往这台 Mac 自己的开机项里写。Windows 只确认了能编。

## 要知道的
- Mac、Windows、没有 crontab 的 Linux 桌面，要登录以后才起；Linux 的 crontab 不用登录。
- 打开开关以后又装了新工具、PATH 变了，关一下再开就换成新的。
- 开机项是整个用户一条：同一个用户有两份 EDITH 数据时，后开的顶掉前面的。
