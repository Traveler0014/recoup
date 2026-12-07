# 自检

## 目标

确认这台机器上的配置、数据库、信号和渲染都能用。
每一步都给出「应该看到什么」。没看到就是没通过。

## 1. 运行自检

```powershell
& "$env:LOCALAPPDATA\Recoup\recoup.exe" selftest
```

该命令会：

- 读取配置，打印关键生效值与来源。
- 打开 `data_dir\recoup.sqlite`，做一次写入探测。
- 读取 idle、锁屏、显示器电源、全屏状态。
- 在 Windows 上另起子进程，测量首帧、眨眼延迟和内存。
- 调用 `powercfg /requests` 检查是否持有电源请求。

因此它需要几秒到十几秒，并会短暂创建窗口。

## 2. 逐项判读

| 输出 | 通过标准 | 不通过时 |
|---|---|---|
| `[配置] 字段 … 0 错误，0 警告` | 0 错误。警告可接受 | 按 `文件:行:列` 修配置 |
| `[数据] 写入探测 可用` | 显示可用 | 检查目录权限与磁盘 |
| `[信号] idle … 秒` | 有数字 | 无数字时检查会话类型 |
| `[信号] 锁屏` | `是` 或 `否`，并有 `锁屏原始值` | 对照原始值确认读的是当前 session |
| `[信号] 显示器电源` | `通知可用=true` | 为 false 时显示器熄灭不会进账 |
| `[强证据可用性] 锁屏 可用` | 可用 | 不可用时长休息无法达标 |
| `[强证据可用性] 显示器熄灭 可用` | 可用 | 同上 |
| `[渲染] WebView2` | 有版本号 | 安装 WebView2 Runtime |
| `[渲染] 首帧耗时` | 几百毫秒到 1 秒 | 超过 5 秒说明 WebView2 启动异常 |
| `[渲染] 眨眼层(开)` | `p50` 个位数毫秒；稳态 CPU 接近 0 | 偏高时检查显卡驱动与 WebView2 |
| `[渲染] 眨眼层(关)` | 对照组，无 WebView2 数字 | — |
| `[渲染] 显示器唤醒` | `powercfg 干净` 或提示需要管理员 | 管理员终端复核 |

`锁屏原始值` 会打印本进程 pid、session id、该 session 的 `ConnectState` 和枚举到的会话。
`ConnectState = 4` 表示 Disconnected，即锁屏。

控制台出现 `Failed to unregister class Chrome_WidgetWin_0. Error = 1412` 可以忽略。
这是 WebView2 退出时的噪音，1412 表示类不存在。

## 3. 验证锁屏链路

```powershell
& "$env:LOCALAPPDATA\Recoup\recoup.exe" watch
```

依次做四个动作：

| 动作 | 应看到 |
|---|---|
| 按 `Win+L`，等 2 秒再解锁 | `lock on`，然后 `lock off`。两秒不够写出 `away_observed` |
| 锁屏或离开超过 2 分钟，再回来碰键鼠 | `away_observed`（强证据）。时长门槛是 `ledger.self_initiated_min`，事件在离开结束时写 |
| 让显示器自动熄灭，再唤醒 | `display on → off` 或 `display on → dimmed`，然后再回到 `on`。`off` 和 `dimmed` 都是强证据 |
| 全屏播放视频，再退出 | `suppression enter(fullscreen)`，然后 `suppression exit` |
| 停手超过 2 分钟，再碰键鼠 | idle 档位上升。回来之后出现 `away_observed`（弱证据）。人还没回来时这条事件还没写 |

弱证据只还债，不清零「连续未有效休息」。

## 4. 视觉验收

预览绕过调度和抑制，不写账本事件。

```powershell
recoup preview --preview bar   --seconds 20
recoup preview --preview hud   --seconds 20
recoup preview --preview dim   --seconds 15
recoup preview --preview blink --seconds 20
recoup preview --preview full  --seconds 15
```

看不见时用调试参数区分「没画」和「画了但看不见」：

- `--fill`：画成不透明色块。先确认位置与尺寸，再恢复设计值。
- `--facts`：打印窗口自述（可见性、矩形、扩展样式、分层 alpha）。

## 5. 延迟与故障注入

```powershell
recoup bench --runs 10
recoup bench --layer off
recoup bench --stall
recoup bench --kill-mid-blink
```

`--stall` 是唯一能端到端验证看门狗的注入：页面还活着、画布全黑，但不再上报进度。
此时只有宿主看门狗能解除黑屏。

预期：

| 时刻 | 事件 |
|---|---|
| 约 0.6 秒 | 页面进入全黑 |
| 约 1.1 秒 | 看门狗触发并隐藏窗口 |
| 之后 | 屏幕恢复 |

`--kill-mid-blink` 测的是渲染进程崩溃后的恢复，不证明看门狗。透明窗口失去内容后，桌面会自己透出来。

## 6. 电源请求复核

在管理员终端、机器空闲时运行：

```powershell
powercfg /requests
```

输出中不应出现 `recoup`。程序不调用 `SetThreadExecutionState` 或 `PowerCreateRequest`，按构造不持有显示或系统电源请求。
