# 运行时参考：文件、进程、窗口、线程

本文描述程序启动后会产生什么、依赖什么。用于排查资源和行为问题。

## 生成的文件

| 路径 | 内容 | 何时产生 |
|---|---|---|
| `%APPDATA%\recoup\config.toml` | 配置 | 仅 `recoup config init` |
| `data_dir\recoup.sqlite` | 事件与派生表 | 首次打开数据库 |
| `data_dir\recoup.sqlite-wal` | WAL 日志 | 写入期间 |
| `data_dir\recoup.sqlite-shm` | WAL 共享内存 | 写入期间 |
| `%TEMP%\recoup-warmup.txt` | 首帧耗时 | `selftest` |
| `%TEMP%\recoup-bench-on.json` | 眨眼基准 | `selftest` |
| `%TEMP%\recoup-bench-off.json` | 对照组基准 | `selftest` |
| `%TEMP%\recoup-bench.json` | 手工 `bench` 默认输出 | `bench` |
| WebView2 user data | Cache、GPUCache 等 | 首次创建 WebView |

默认 `data_dir` 是 `~/.local/share/recoup`。Windows 上 `HOME` 可能不存在，此时使用 `USERPROFILE`，实际路径是 `C:\Users\<用户名>\.local\share\recoup`。

程序不写注册表，唯一例外是 `general.autostart = true` 时的
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Recoup`。
不安装服务，不创建计划任务，不写日志文件。

## 进程

### `recoup gui`

| 进程 | 数量 | 说明 |
|---|---|---|
| `recoup.exe` | 1 | 主进程 |
| `msedgewebview2.exe` | 通常 5 到 7 个 | 浏览器、GPU、utility 和每个窗口的渲染进程 |

`gui` 创建两个 WebView 窗口：`veil` 和 `iris`。
`transitions.enabled = false` 时只创建 `veil`。
`selftest` 的 `warmup` 子进程会额外创建一个 `hud` 窗口测首帧，随后退出。

内存参考值（双屏、开启过场层、10 次采样）：

| 部分 | 数值 |
|---|---|
| 宿主进程 | 约 50 MB |
| WebView2 子进程合计 | 约 100 到 150 MB |

具体数值随窗口数量、页面和 Chromium 版本变化。以本机 `selftest` 输出的 `眨眼层(开)` 为准。
`bench --layer off` 报告的是「不建任何 WebView」的对照值，不代表 `gui` 的实际占用。

### `recoup run`

只有 `recoup.exe` 一个进程。不创建窗口，不加载 WebView2。

### `recoup selftest`

父进程依次启动：

1. `recoup warmup`：创建窗口、等首帧、写文件、退出。
2. `recoup bench --runs 10`：创建过场层、采样、写文件、退出。
3. `recoup bench --runs 10 --layer off`：不建过场层，写文件、退出。

还会调用一次 `powercfg /requests`。

## 窗口

| 窗口 | 类或标题 | 样式 | 位置与尺寸 | 可见性 |
|---|---|---|---|---|
| 电源通知 | `RecoupPowerNotify` | message-only | 0×0 | 永不可见 |
| 控制平面 | `RecoupControlPlane` | 分层、置顶、工具窗口、不抢焦点、点击穿透 | 预告条 560×36；HUD 420×32；dim 面铺满目标屏 | 按状态显示 |
| 覆盖层 | Tauri 窗口 `veil` | 同上 | 虚拟桌面或主屏，按 `on_top_all_monitors` | 休息页或过场需要遮挡时显示 |
| 过场层（`transitions.enabled = true` 时） | Tauri 窗口 `iris-<n>` | 同上，并设置 `WDA_EXCLUDEFROMCAPTURE` | 虚拟桌面或主屏 | 始终存在且透明；眨眼时绘制 |
| 托盘图标 | 通知区图标 | — | — | 始终 |

要点：

- 程序没有主窗口。`tauri.conf.json` 的 `windows` 为空。
- `veil` 和 `iris` 是长期存在的置顶窗口。置顶保持线程每 800 毫秒重申一次 `HWND_TOPMOST`。
- 角落 HUD 由控制平面绘制，不是 WebView。
- `iris` 覆盖整个虚拟桌面，点击穿透，且不进入截图和录屏。
- 过场层只在 `transition_in = "iris"` 的层使用。默认 micro 不使用。
- 原生 `dim` 面不依赖 WebView2。

## 线程与定时器

| 线程 | 周期 | 工作 |
|---|---|---|
| Tauri 主事件循环 | 事件驱动 | 窗口、托盘、消息泵 |
| 电源通知 | 事件驱动 | 监听显示器电源变化 |
| 键盘钩子 | 每次按键 | 识别推后、长按、应急组合键 |
| 控制平面 | 消息驱动 | GDI 绘制预告条、HUD、dim 面 |
| tick | 1 秒 | 采样信号、推进引擎、写事件、更新呈现 |
| 余额刷新 | 5 秒 | 从事件流重算余额和今日水量 |
| 自适应 | 5 分钟 | 按最近 24 小时跳过率重算阈值 |
| 配置检查 | 20 秒 | 比较配置文件修改时间 |
| 过场看门狗 | 100 毫秒 | 检查过场 deadline，超时强制隐藏 |
| 置顶保持 | 800 毫秒 | 对覆盖层和过场层重申置顶 |
| 预热 | 启动一次 | 等覆盖层首帧后隐藏 |
| 过场重建 | 故障时 | 在预告期重建过场窗口 |

## 系统调用

| 用途 | API |
|---|---|
| 空閒时长 | `GetLastInputInfo` |
| 锁屏 | `WTSQuerySessionInformation(WTSConnectState)` |
| 显示器电源 | `RegisterPowerSettingNotification(GUID_CONSOLE_DISPLAY_STATE)` |
| 全屏与演示 | `SHQueryUserNotificationState`、前台窗口矩形与显示器矩形 |
| 鼠标所在屏 | `GetCursorPos`、`EnumDisplayMonitors` |
| 显示器信息 | Tauri `available_monitors`、`primary_monitor` |
| 置顶与穿透 | `SetWindowPos`、`SetWindowLongPtr`、`SetLayeredWindowAttributes` |
| 排除录屏 | `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` |
| 键盘 | `SetWindowsHookExW(WH_KEYBOARD_LL)` |
| 电源请求自检 | `powercfg /requests` |

这些调用都不需要管理员权限。`powercfg /requests` 的外部证据需要管理员终端。

## 启动顺序（`gui`）

1. 启动电源通知线程。
2. 读取配置。有错误则退出码 2。
3. 创建数据目录，打开数据库，启用 WAL。
4. 收尾上一次进程留下的半截会话/休息（见[事件与数据库](events.md)）。
   事件 id 带启动时间戳，跨进程不重名。
5. 从事件流计算余额。
6. 根据 `autostart` 写入或删除启动项。
7. 创建覆盖层窗口，初始隐藏。
8. 在后台线程创建过场层。等待首帧不阻塞主线程。
9. 创建托盘菜单。
10. 启动看门狗、键盘钩子、tick 线程、置顶保持线程。
11. 预热覆盖层。隐藏窗口不出帧，预热失败不影响运行。

首帧耗时通常在 0.5 到 1 秒。过场层在后台创建，因此不影响启动后的消息泵。

## 运行期 IO

| 操作 | 频率 |
|---|---|
| 读 `recoup.sqlite` 全量事件 | 每 5 秒，或产生事件后 |
| 写 `events` 与派生表 | 产生事件时 |
| 读配置文件元数据 | 每 20 秒 |
| 读事件流做自适应 | 每 5 分钟 |
| 更新托盘 tooltip | 内容变化时，最多约每 10 秒 |
| 推送覆盖层 JSON | 覆盖层可见时每 1 秒 |
| 更新原生 HUD | 每 1 秒，按 `hud.fields` 和 `hud.during_work` |

## 网络

程序代码不创建 socket。页面是本地资源。
WebView2 使用默认浏览器参数，程序没有主动联网逻辑。

## 退出行为

| 方式 | 行为 |
|---|---|
| 托盘「退出」 | `app.exit(0)`。主循环收到退出事件后结算进行中的休息，写 `work_ended` 与 `session_closed` |
| `Ctrl+C` | 进程直接结束。不结算 |
| 任务管理器结束 | 同 `Ctrl+C` |
| 崩溃 | 事件流安全。最多留下一个未结算的休息 |

## 资源上限

- 事件流没有自动清理。事件数量随时间线性增长。
- 余额每次从全量事件重算。事件达到数十万条时，5 秒一次的重算会变慢。
- WebView2 的内存由 Chromium 管理，不随窗口隐藏而释放。
