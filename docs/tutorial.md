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
base_interval = "60s"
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

预期输出第一行是 `0 个错误，0 个警告`。

## 3. 启动

```powershell
& "$dest\recoup.exe" gui --config "$tut\config.toml"
```

托盘出现图标。右下角出现 HUD。

## 4. 观察一次完整休息

1. 保持键鼠操作约 1 分钟。
2. 顶部出现预告条，显示连续时间、债、倒计时和 `F8 推后`。
3. 预告结束进入休息：屏幕压暗 25%，HUD 显示「已计入 0s / 需 10s」。
4. 停止输入整个休息（约 10 秒）。HUD 的「已计入」开始增加。
5. 10 秒后压暗消失。

预期结果：

- 压暗持续约 10 秒。
- 休息期间一直操作键鼠时计时会暂停，HUD 显示「在键鼠前，不计入」。
  这是设计行为：没有休息证据就没有信用。
- 按 `F8` 可以把这次休息推后 5 分钟，条上会显示「已推后 5 分钟」；
  按 `Ctrl+Alt+Shift+X` 记为系统跳过，同样会显示一句确认。

## 5. 检查数据

在另一个终端运行：

```powershell
& "$dest\recoup.exe" report --config "$tut\config.toml"
```

预期看到：

- 干预模式一行有时间范围。
- `完成 1`，`跳过 0`。
- 「离席」为弱证据，时长大于 0（前提是你在休息期间停手了）。
- `A1` 的判定取决于信用是否达到 `min_credit`。

也可以用实时事件流观察：

```powershell
& "$dest\recoup.exe" watch --config "$tut\config.toml"
```

按一次 `Win+L`，等 2 秒解锁。应看到 `lock on` → `lock off`，随后出现 `away_observed`。

## 6. 清理

1. 关闭 `gui`：托盘菜单选择「退出」，或在终端按 `Ctrl+C`。
2. 删除临时目录：

```powershell
Remove-Item -Recurse -Force "$env:TEMP\recoup-tutorial"
```

## 下一步

- 长期使用：读[自用一周](how-to/run-a-week.md)。
- 理解机制：读[一次休息的生命周期](explanation/break-lifecycle.md)。
- 配置全部键：读[配置参考](reference/config.md)。
