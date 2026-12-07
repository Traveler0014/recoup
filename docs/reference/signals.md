# 信号参考

程序只把信号当作事实，判定在账本里。本文列出每个信号的来源、用途和失效时的行为。

## 离席信号

| 信号 | API | 证据级别 | 用途 | 失效时 |
|---|---|---|---|---|
| `session_locked` | `WTSQuerySessionInformation(WTSConnectState)` | 强 | 计划内休息记 `away`；计划外离席；清零连续段 | 视为未锁屏 |
| `display_off` | `RegisterPowerSettingNotification` + `WM_POWERBROADCAST` | 强 | 同上。`off` 和 `dimmed` 都算，`on` 不算 | 状态恒为 `on` |
| `idle` | `GetLastInputInfo` | 弱 | 计划内休息记 `idle`；计划外离席只还债 | 返回 0，视为在键鼠前 |

强证据写入 `AwayObserved.strong = true`。弱证据写入 `strong = false`，只还债，不清零 `unrested_s`。

计划内休息的证据划分：

- 锁屏或显示器关闭：计入 `away_s`，置信度 `high`。
- 屏幕亮着且输入停止超过 `break_idle_threshold`：计入 `idle_s`，置信度 `medium`。
- 人在键鼠前：遮挡层（`enforce = hold_key` / `away`）暂停计时；`enforce = none` 的微休息
  继续走完，但拿不到信用。

## 抑制信号

| 原因 | 来源 | 行为 |
|---|---|---|
| `fullscreen` | 前台窗口盖满它所在的显示器、不是本程序、且没有标题栏、没最大化、也不是桌面或任务栏 | 不弹提醒。已经打开的离席窗口丢掉。工作仍记账 |
| `presentation` | 上面没判成全屏时，再看 `QUNS_PRESENTATION_MODE` | 同上 |
| `user_paused` | 托盘「暂停」。不是 `[inputs].suppress` 里的一项 | 同上 |

`busy_fullscreen` 可以写进 `[inputs].suppress`，校验会通过。当前没有任何信号写出这个原因，写上它不会多抑制任何窗口。

抑制不是离席。人在屏幕前看视频，不应被记成走开。

`[inputs].suppress` 决定哪些原因生效。未知原因在配置校验时报错。

## 显示与窗口

| 数据 | API | 用途 |
|---|---|---|
| 显示器列表、DPI、位置 | `EnumDisplayMonitors`、`GetDpiForMonitor`、Tauri monitor API | 预告条定位、覆盖层尺寸 |
| 鼠标位置 | `GetCursorPos` | 预告条出现在鼠标所在屏 |
| 前台窗口矩形 | `GetForegroundWindow`、`GetWindowRect` | 判断全屏 |
| 窗口所属进程 | `GetWindowThreadProcessId` | 排除本程序自己的窗口 |
| 窗口是否最大化 | `IsZoomed`、`IsIconic` | 最大化窗口的矩形也盖满显示器，它不是全屏应用 |
| 窗口是否有标题栏 | `GetWindowLongW(GWL_STYLE) & WS_CAPTION` | 同上：有边框的窗口不是全屏 |
| 窗口类名 | `GetClassNameW` | 桌面与任务栏（`Progman`、`WorkerW`、`Shell_TrayWnd`）不算全屏 |

排除本程序很重要：过场层本身是跨屏置顶全屏窗口。不排除的话，第一次休息后会永久自我抑制。
排除最大化窗口同样重要：点一下桌面、或在最大化的终端里打字，矩形都盖满显示器；
只看矩形会把提醒无限期抑制掉（现场数据里出现过每分钟一次的抖动）。

## 键盘

| 按键 | 默认 | 行为 |
|---|---|---|
| 推后 | `F8` | 写 `INTENT_POSTPONE` |
| 长按结束 | `Space`，1.2 秒 | 写 `INTENT_HOLD_END` |
| 应急 | `Ctrl+Alt+Shift+X` | 写 `INTENT_EMERGENCY` |

实现方式是低级键盘钩子 `WH_KEYBOARD_LL`。回调只写原子变量，不做判定、不阻塞输入。
钩子安装失败时程序继续运行，只少了手动入口。

按键可配置，见[配置参考](config.md) 的 `[interaction]`。

## 信号不可用时

| 现象 | 影响 | 处理 |
|---|---|---|
| 锁屏读不到 | 长休息可能永远不达标 | 检查 `selftest` 的 `锁屏原始值`。确认读的是当前 session |
| 显示器通知注册失败 | 熄屏不会进账 | 依赖锁屏和 idle；`selftest` 会报告 `通知可用=false` |
| idle 读取失败 | 无法判定离席 | 程序返回 0，按「人在」处理，不会误判 |
| 全屏检测失败 | 可能在视频全屏时弹提醒 | 用托盘「暂停」临时抑制 |
| 键盘钩子失败 | 无法使用 F8、长按、应急 | 用托盘菜单操作 |

## 证据与信用对照

| 证据 | 信用 | 清零 `unrested_s` |
|---|---|---|
| 锁屏 / 熄屏 ≥ `self_initiated_min` | 满额 | 是 |
| 屏幕亮着但 idle ≥ `self_initiated_min` | 半额 | 否 |
| 计划内休息，`credited_s ≥ min_credit`，且 `away_s ≥ require_away` | 按公式 | 是 |
| 计划内休息但信用不足 | 按公式 | 否 |
| 跳过 | 0 | 否 |
| 零信用完成 | 0 | 否 |
