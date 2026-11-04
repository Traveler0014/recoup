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
| `trusted_mode = true` | 该模式不遮挡屏幕，只显示 HUD |
| 处于全屏、演示或托盘暂停 | `recoup watch` 里应有 `suppression enter` |
| 人不在键鼠前 | idle 超过 15 秒时不会弹提醒 |
| 会话刚开始 | 前 60 秒不提醒 |
| 刚退出抑制 | 之后 60 秒不提醒 |
| 刚结算过 | 冷却 5 分钟 |
| 刚被推后 | 推后期间不提醒；连续推后超过 3 次后忽略推后 |
| 配置有错误 | `recoup config check` 看 `文件:行:列` |
| 债和连续时长都没到阈值 | 看托盘 tooltip 的两个数字 |

## 长休息一直不达标

长休息要求真实离席。检查：

```powershell
recoup selftest
```

- `[强证据可用性]` 的锁屏、显示器熄灭都应为可用。
- 长休息期间在 HUD 看到「你在键鼠前，这不算休息」时，计时已暂停。
- 默认要求离席 4 分钟（`min_credit = 240s`，`require_away = 240s`）。
- 最可靠的强证据是离开时按 `Win+L`。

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
Copy-Item "$env:LOCALAPPDATA\recoup\recoup.sqlite" "$env:TEMP\recoup-backup.sqlite"
```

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
