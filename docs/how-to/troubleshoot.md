# 排错

## 屏幕被压暗或变黑

按严重程度依次尝试：

1. 等待 2 秒。过场看门狗会在超时后强制隐藏过场层。
2. 按 `Ctrl+Alt+Shift+X`。这是应急出口，会记为一次系统跳过。
3. 从托盘退出，或结束 `recoup.exe` 进程。

账本不受影响。事件是追加写的，强杀进程最多留下一个未结算的休息，不会破坏已有记录。

如果黑屏反复出现，运行：

```powershell
recoup bench --stall
```

观察 `watchdog_fired_ms` 是否在 1.5 秒内。若没有，说明看门狗没有运行，提交问题并附上输出。

## 该提醒时不提醒

按顺序检查：

| 可能原因 | 检查方式 |
|---|---|
| `trusted_mode = true` | 该模式不压暗、不眨眼。预告条和休息期间的 HUD 仍在。默认是 `false` |
| 处于全屏、演示或托盘暂停 | `recoup watch` 里应有 `suppression enter` |
| 人不在键鼠前 | idle 超过 15 秒时不会弹提醒 |
| 会话刚开始 | 前 60 秒不提醒 |
| 刚退出抑制 | 之后 60 秒不提醒 |
| 刚结算过 | 冷却 5 分钟 |
| 刚被推后 | 推后期间不提醒；连续推后超过 3 次后忽略推后 |
| 配置有错误 | `recoup config check` 看 `文件:行:列` |
| 债和连续时长都没到阈值 | 看托盘 tooltip 的两个数字 |
| 前台是最大化的窗口或桌面 | 只有无边框全屏（视频、游戏、演示）才算抑制 |

如果抑制事件密集出现（`recoup report` 里「抑制：N 次」增长很快），用
`recoup watch` 看抑制是否在抖动。抖动多半来自把最大化窗口或桌面当成全屏，
已在本版修复；仍有抖动时记下当时的应用与时间。

## 长休息一直不达标

长休息要求真实离席。检查：

```powershell
recoup selftest
```

- `[强证据可用性]` 的锁屏、显示器熄灭都应为可用。
- 长休息期间在 HUD 看到「在键鼠前，不计入」时，计时已暂停。
- HUD 的「已计入」是**按证据算出的信用**，不是计时器读数；停在 0 说明没有离席证据。
- 默认要求离席 4 分钟（`min_credit = 240s`，`require_away = 240s`）。
- 最可靠的强证据是离开时按 `Win+L`。

## 连续时长显示成几百上千小时

事件流里留下了一个没有收尾的工作区间（进程被强杀、机器休眠），账本把它整段算成了工作。

- 本版启动时会自动补写收尾事件，并把单个工作区间上限设为 4 小时。
- 旧数据里的那一段不会自己变短：`recoup report` 的历史段可能仍然偏大。
  想要干净的历史，把 `data_dir\recoup.sqlite` 备份后删掉，从今天重新开始记。

## 按了键没有反应

- 预告期可用的键：推后键（默认 `F8`）、应急出口。长按结束键只在休息计时期间有效。
- 被接受的动作会在条上显示一句确认（「已推后 5m」）。没有出现确认说明这次按键
  没有被接受：可能不在对应阶段，或推后次数已用完。
- 键名来自配置：`interaction.postpone.key`、`interaction.hold_dismiss.key`、
  `interaction.emergency`。条上的提示用的是配置里的名字。

## 配置改了没生效

- 程序每 20 秒检查一次文件修改时间。
- 有错误的配置会被拒绝，旧配置继续生效。控制台会打印提示。
- 以下配置需要重启：`data_dir`、`autostart`、`transitions.enabled`、按键、托盘理由。
- 用 `recoup config check --dump-effective` 确认最终生效值及其来源。

## 数据库被占用

`selftest`、`report` 与运行中的 `gui` 可能同时打开数据库。
程序已启用 WAL 和 5 秒忙等待。仍然失败时：

1. 退出 `gui`。
2. 重新运行命令。
3. 若数据库损坏，先复制 `recoup.sqlite`，再删除重建。

## 开机自启没有生效

1. 确认配置里是 `autostart = true`。
2. 启动一次 `gui`。
3. 检查注册表：

```powershell
Get-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name Recoup
```

值应指向当前的 `recoup.exe`，并带 `gui` 参数。
如果 exe 被移动，重新启动一次 `gui` 会更新路径。

## 看不到托盘图标

- Windows 11 默认把新图标放进「隐藏的图标」弹出面板。
- 检查任务管理器里是否有 `recoup.exe`。
- 托盘创建失败时，程序仍会运行，但没有暂停、推后、跳过入口。

## WebView2 相关错误

- `Failed to unregister class Chrome_WidgetWin_0. Error = 1412`：退出噪音，可忽略。
- `[渲染] WebView2 未找到`：安装 WebView2 Runtime。
- `首帧耗时` 超时：检查显卡驱动、远程桌面会话、受管系统的 WebView2 策略。

## 数据看起来不对

先备份：

```powershell
Copy-Item "$env:USERPROFILE\.local\share\recoup\recoup.sqlite" "$env:TEMP\recoup-backup.sqlite"
```

这是默认 `data_dir`。配置里改过 `general.data_dir` 时，复制那个目录下的 `recoup.sqlite`。库正在写入时，把旁边的 `-wal` 和 `-shm` 一起复制。

然后：

- 用 `recoup report` 看数据质量一节。`区间重叠被拒 > 0` 表示采集层区间划分出错。
- 用 `recoup replay --hours 24` 看决策时间线。
- 不要手工修改 `events` 表。派生表可以重建，事件流不能。

## 已知限制

- `image`、`html`、`video`、`process` 主题未实现。
- 评分 UI 与喝水按钮未实现；喝水只能通过 `recoup water` 命令记录。
- 事件流没有自动清理。长期使用需要自行归档数据库。
- 直接按 `Ctrl+C` 或强杀进程不会执行退出结算。请使用托盘「退出」。
- 托盘理由列表和按键只在启动时读取，热重载不更新。
