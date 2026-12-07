# 自用一周

## 目标

连续采集 7 天的数据，周末用报告回答三个问题：

1. 债是否只在有证据的休息后减少。
2. 关掉界面或跳过提醒是否不会清债。
3. 跳过集中在什么时段、什么理由。

## 1. 准备配置

```powershell
& "$env:LOCALAPPDATA\Recoup\recoup.exe" config init
notepad "$env:APPDATA\recoup\config.toml"
```

至少确认一项：

```toml
[ledger]
utc_offset_min = 480        # 北京时间。按 UTC 切天会让「今天」错位
```

`trusted_mode` 默认是 `false`（会遮挡）：

- 微休息压暗屏幕，没有可关闭的按钮。
- 短休息先眨眼，再进入暗场。提前结束需要长按空格 1.2 秒。
- 长休息要求离席。检测到键鼠输入时暂停计时，HUD 提示「在键鼠前，不计入」。
- 应急出口：`Ctrl+Alt+Shift+X`，会记为系统跳过。

想在干预前先量一周「没有这个工具时我本来会怎样」，把 `trusted_mode` 设成 `true`：
不遮挡、只记账，报告里那一段会标成「基线」。两种模式都记账，不变量相同。

## 2. 处理 FadeTop

如果机器上装有 FadeTop，先完全停掉：

```powershell
Get-Process FadeTop -ErrorAction SilentlyContinue | Stop-Process
Remove-Item "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Startup\FadeTop*.lnk" -ErrorAction SilentlyContinue
Get-ScheduledTask | Where-Object { $_.TaskName -like '*FadeTop*' } | Disable-ScheduledTask
```

原因：两套置顶窗口会争抢层级，而且 FadeTop 本身就是干预，会污染基线。

## 3. 启动方式

窗口与托盘：

```powershell
& "$env:LOCALAPPDATA\Recoup\recoup.exe" gui
```

无窗口，只记账：

```powershell
& "$env:LOCALAPPDATA\Recoup\recoup.exe" run
```

开机自启：在配置里设 `general.autostart = true`，然后启动一次 `gui`。
程序会写入 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Recoup`，不需要管理员权限。
设回 `false` 再启动一次会删除该值。

## 4. 每天检查一次

```powershell
& "$env:LOCALAPPDATA\Recoup\recoup.exe" selftest
```

重点看：

- 写入探测可用。
- 锁屏和显示器熄灭都可用。
- 托盘 tooltip 显示债和连续未有效休息时长。

如果长休息一直不达标，按一次 `Win+L` 再解锁，这是最便宜的强证据。

## 5. 周末读报告

```powershell
& "$env:LOCALAPPDATA\Recoup\recoup.exe" report
```

报告按 `trusted_mode` 分成「基线（只记账）」和「干预（严格）」两段，并直接给出 A1/A2/A3 判定。

| 指标 | 位置 | 说明 |
|---|---|---|
| 债峰值与被清空次数 | 「债」一行 | 清空时是否伴随离席 |
| 跳过率与理由分布 | 「跳过」一行 | 高频跳过说明提醒时机不合适 |
| 强证据 / 弱证据离席 | 「离席」一行 | 强证据是锁屏或熄屏，才能清零连续段。弱证据次数里也包含 `away_s = 0` 的结算 |
| 最长连续未有效休息 | 同名一行 | 周报头号数字 |
| 区间重叠被拒 | 数据质量 | 大于 0 表示采集层区间划分出错 |

需要逐条看时用 `--json`：

```powershell
recoup report --json > report.json
```

回放时间线：

```powershell
recoup replay --hours 24 --assume done
recoup replay --hours 24 --assume skip
recoup replay --hours 24 --assume away
```

`--assume` 表示假设每次休息都以该结果结束，用于比较最乐观和最悲观剧本。
不带 `--demo` 时读取真实事件库。

## 6. 一周结束

- 用托盘「退出」，不要直接结束进程。正常退出会结算进行中的休息并关闭会话。
- 备份 `data_dir\recoup.sqlite`。
- 根据报告调整：
  - 跳过集中在「正想到关键处」：把 `interaction.pre_announce` 调长，或打开 `natural_pause`。
  - 跳过集中在「开会」：把对应层的 `when.every` 或 `when.work_continuous` 调长，或使用 `trusted_mode = true`。`ledger.base_interval` 不参与调度。
  - 长休息总不达标：确认锁屏 / 熄屏信号可用，并养成离开时 `Win+L` 的习惯。

## 7. 一周内可以改配置

程序每 20 秒检查一次配置文件修改时间。改完保存，约 20 秒内生效。

以下改动**不会**热更新：

- `general.data_dir`
- `general.autostart`
- `transitions.enabled`
- `interaction` 里的按键
- 托盘菜单里的理由列表
- 窗口相关设置

这些需要重启。修改有错误时，程序保留旧配置并在控制台打印提示。
