# Spike：WebView2 透明置顶窗口

本文记录一次技术验证：能否用 WebView2 做一个跨屏、透明、点击穿透、置顶的过场层。
结论用于决定过场层的实现方式。

## 结论

可行。以下条件在 Windows 11 + WebView2 151 上同时成立：

- 逐像素 alpha 与桌面正确合成。
- 鼠标点击穿透。
- 持续重绘。
- 不抢焦点。
- 多显示器可用。

实现形态：Tauri v2 + `transparent(true)` + `always_on_top(true)` +
`focusable(false)` + `set_ignore_cursor_events(true)`。

有一个必须处理的副作用：穿透点击会激活下层窗口，并把下层窗口抬到同为置顶的覆盖层之上。
覆盖层可见期间需要周期性重申 `HWND_TOPMOST`。产品里的预告条也适用。

## 环境

| 项 | 值 |
|---|---|
| 系统 | Windows，WSL2 中交叉编译 |
| WebView2 Runtime | 151.0.4129.93 |
| 框架 | Tauri 2.11.5、wry 0.55.1、tao 0.35.3、windows-rs 0.61.3 |
| 显示器 | 1920×1080 @ (0,0)；1920×1080 @ (-1920,2)；缩放 100% |
| 采集时会话状态 | 控制台锁屏 |

锁屏时仍可读取 Default 桌面的合成像素，因为 `GetDC(NULL)` 取的是调用线程所在桌面。
这一点用 `scripts/probe-desktop.ps1` 单独验证过。

## 方法

一次性工具在 `spike/webview-transparent/`。每个 case 创建两层窗口：

- 垫底层：四色象限，模拟用户桌面。
- 覆盖层：被测对象。

四种独立证据：

1. 桌面合成像素：`GetDC(NULL)` + `BitBlt`，取 DWM 合成后的结果。
2. 覆盖层自拍：`PrintWindow(PW_RENDERFULLCONTENT)`。用于区分「没画」和「画了但没合成」。
3. 命中测试：`WindowFromPoint` + `GetAncestor(GA_ROOT)`。
4. 真实鼠标：`SendInput` 发送点击，读取垫底层页面的计数。

页面到宿主的状态通过 `location.hash` 传递。Tauri 不会把 `document.title` 同步到窗口标题，
而读取 URL 片段不需要 IPC 权限。

## 结果

`L` = `WS_EX_LAYERED`，`T` = `WS_EX_TRANSPARENT`。

| case | L | T | 内容 | 穿透 | 说明 |
|---|---|---|---|---|---|
| `veil` | 0 | 0 | 正确混合 | 否 | 对照组 |
| `veil_ct` | 1 | 1 | 正确 | 是 | Tauri 默认形态 |
| `disc` | 1 | 1 | 圆内实心，圆外透明 | 是 | 虹膜形态 |
| `disc_nolayered` | 0 | 1 | 正确 | 否 | 去掉 LAYERED 会失去穿透 |
| `layer_lwa` | 1 | 1 | 正确 | 是 | 补 `LWA_ALPHA` 也可用 |
| `anim` | 1 | 1 | 连续两帧不同 | 是 | 分层窗口可持续重绘 |
| `anim_nolayered` | 0 | 1 | 正确 | 否 | 同上 |
| `opaque` / `opaque_ct` | 0/1 | 0/1 | 正确 | 否/是 | 不透明退路 |
| `ring_region` | 0 | 0 | 洞内桌面，洞外纯黑 | 洞内 | `SetWindowRgn` 硬边退路 |
| `secondary` | 1 | 1 | 正确 | 是 | 副屏同样成立 |

`disc` 的关键采样：

- 圆内 `(0,255,74)` 等于覆盖层自拍值。
- 圆外四个采样点逐个等于基准色。

这证明圆外是真的透明，不是黑底冒充。
`ring_region` 的洞外采样为 `(0,0,0)`，说明纯黑不发光可以做到。

## 实现要点

### 使用 Tauri 默认形态

`set_ignore_cursor_events(true)` 在 Windows 上添加 `WS_EX_TRANSPARENT | WS_EX_LAYERED`。
`transparent(true)` 使用 DWM blur-behind。两者叠加工作正常。
去掉 `WS_EX_LAYERED` 会失去穿透。

### 周期性重申置顶

穿透点击会激活下层窗口，并把它抬到置顶覆盖层之上。
覆盖层可见期间，每 800 毫秒调用一次：

```
SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0,
             SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE)
```

### 分阶段切换穿透

| 阶段 | 穿透 | 理由 |
|---|---|---|
| 过场 | 开 | 1 秒动画不应打断操作 |
| 休息 | 关 | 不让人随手点掉；长按结束由全局按键处理 |
| 预告条 | 开 | 不阻挡操作 |

`focusable(false)` 对应 `WS_EX_NOACTIVATE`。实测点击穿透与否都不改变前台窗口。

## 对设计的影响

- 过场层使用透明 Canvas 覆盖层，不需要准备不透明主方案。
- 保留一个不透明 + 挖洞的代码分支作为退路。某些驱动上透明路径失效时可以切换。
- 页面用 `location.hash` 主动上报 `ready`、`dark`、`done`。
  宿主读取 URL 片段，不依赖 IPC，也不需要 capability 文件。
- 锁屏时也能采集像素，便于无人值守验证。但不能替代一次肉眼验收。

## 未验证项

| 项 | 状态 |
|---|---|
| 肉眼观感 | 采集时锁屏。解锁后需要补一次目视 |
| DPI 非 100% | 未测。Per-Monitor-V2 下的坐标语义需要单独一轮 |
| 长时间稳定性 | 每个 case 只跑几秒。闪烁、DWM 重组、显存占用未测 |
| 帧节拍 | 只证明两帧不同，未测帧率与抖动 |
| 每屏一个窗口 | 未测。当前是一个跨屏窗口 |
| 其他置顶程序 | 存在竞争。重申置顶能压住，但本质是先到先得 |

## 复现

```bash
cd spike/webview-transparent
cargo xwin build --target x86_64-pc-windows-msvc --offline
bash scripts/run-spike.sh
```

单跑一个 case：

```powershell
%LOCALAPPDATA%\Temp\recoup-spike\recoup-spike-webview.exe --case disc --out <dir>
```

原始报告在 `.handoff/spike-raw/reports/`。
`scripts/analyze.py` 包含判定算法。
