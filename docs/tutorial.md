# 教程：跑通第一次休息

本教程用一份临时配置，在约 2 分钟内看到完整的「预告 → 休息 → 结算」。
不会修改你的日常配置和数据。

## 前提

- Windows 10 或 11。
- 已安装 WebView2 Runtime。Windows 11 默认自带。
- 已构建 `recoup.exe`。构建方法见 [构建](how-to/build.md)。

下文用 `recoup` 指代可执行文件。未加入 `PATH` 时写完整路径。

## 1. 安装

```powershell
$dest = "$env:LOCALAPPDATA\Recoup"
New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item "target\x86_64-pc-windows-msvc\release\recoup.exe" "$dest\recoup.exe" -Force
& "$dest\recoup.exe" --help
```

最后一条命令应打印子命令列表。

## 2. 写一份临时配置

```powershell
$tut = "$env:TEMP\recoup-tutorial"
New-Item -ItemType Directory -Force -Path $tut | Out-Null
@'
[general]
data_dir = "C:/Users/你的用户名/AppData/Local/Temp/recoup-tutorial/data"

[policy]
trusted_mode = false

[ledger]
debt_cap = "60s"

[interaction]
pre_announce = "5s"

[[breaks]]
tier = "micro"
when = { every = "60s" }
duration = "10s"
min_duration = "8s"
enforce = "none"
min_credit = "5s"
present = "dim"

[transitions]
enabled = false
'@ | Set-Content -Encoding utf8 "$tut\config.toml"
```

把 `你的用户名` 换成实际用户名。也可以直接把 `data_dir` 改成任意可写目录。

检查配置：

```powershell
& "$dest\recoup.exe" config check --config "$tut\config.toml"
```

第二行应包含 `0 个错误，0 个警告`。第一行是配置来源。

## 3. 启动

```powershell
& "$dest\recoup.exe" gui --config "$tut\config.toml"
```

托盘出现图标。休息开始之前，角落没有 HUD。`hud.during_work` 默认是关的。

## 4. 观察一次完整休息

1. 保持键鼠有输入，大约一分钟。会话开始后的 60 秒内不会提醒。中途停手超过 15 秒也不会提醒，那是 `inputs.idle_threshold`。
2. 顶部出现预告条。正文是连续未有效休息时长和债，提示是 `F8 推后` 以及还要等几秒。
3. 预告结束进入休息。屏幕压暗 25%，角落 HUD 出现，显示「已计入 0s / 需 10s」。
4. 这份配置的 `enforce` 是 `none`。人在键鼠前时计时不暂停，大约 10 秒后压暗消失。一直操作键鼠时，「已计入」保持 0。
5. 想看到「已计入」增加，从休息一开始就停手。默认要空闲满 8 秒才记弱证据，所以这 10 秒里只会在末尾记上很短一截，再按 `repay_medium`（默认一半）折算。

短休息和长休息才会在人操作键鼠时暂停计时，HUD 显示「在键鼠前，不计入」。这次教程的 micro 不会。

按 `F8` 可以把这次休息推后。条上显示「已推后 5m」，大约 3 秒。
按 `Ctrl+Alt+Shift+X` 记为系统跳过，条上显示「应急出口：这次记为系统跳过」。

## 5. 检查数据

在另一个终端运行：

```powershell
& "$dest\recoup.exe" report --config "$tut\config.toml"
```

预期看到：

- 一段以 `[干预（严格）]` 开头，后面是时间范围。这份配置从一开始就是干预，不会先出现基线。
- `跳过：0 次`，以及 `完成 1 / 部分 0`。前提是那 10 秒走完了，没有按应急或推后。
- 「离席」一行的弱证据至少 1 次。没有锁屏或熄屏的结算，`away_s` 是 0，周报仍把它计进弱证据。这不表示你离开了座位。
- `A1` 多半是未通过。它要看到债先变成正数、再被信用清成 0，采样间隔是 5 分钟。这次一两分钟的样本通常对不上。它不看 `min_credit`。

也可以用实时事件流观察：

```powershell
& "$dest\recoup.exe" watch --config "$tut\config.toml"
```

按一次 `Win+L`，等 2 秒解锁。应看到 `lock on`，然后 `lock off`。
两秒的锁屏不会写出 `away_observed`。计划外离席默认要满 `ledger.self_initiated_min`（2 分钟），并且这段离开结束时才记。

## 6. 清理

1. 关闭 `gui`：托盘菜单选择「退出」。`Ctrl+C` 不会写会话结束。
2. 删除临时目录：

```powershell
Remove-Item -Recurse -Force "$env:TEMP\recoup-tutorial"
```

## 下一步

- 长期使用：读[自用一周](how-to/run-a-week.md)。
- 理解机制：读[一次休息的生命周期](explanation/break-lifecycle.md)。
- 配置全部键：读[配置参考](reference/config.md)。
