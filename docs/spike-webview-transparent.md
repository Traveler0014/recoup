# Spike：WebView2 透明置顶 click-through 窗口

> 问题：**「过场动画盖住你的桌面再睁开」这条路成立吗？**
> 这是本项目技术上唯一有风险的假设。本文是一次性验证的结论 + 证据 + 没验证到的边界。
>
> 结论：**成立，且不需要退路。** Tauri v2 的 `transparent(true)` + `always_on_top(true)`
> + `focusable(false)` + `set_ignore_cursor_events(true)` 在 Windows 11 + WebView2 151 上
> **同时**做到了：逐像素 alpha 与真实桌面合成、鼠标穿透、持续重绘、不抢焦点、多显示器可用。
> 另有一条必须知道的副作用（见「打穿之后谁在上面」），它不是阻塞项，但要在实现里处理。

## 1. 环境与口径

| 项 | 值 |
|---|---|
| OS | Windows（`\\wsl.localhost` 侧的 WSL2 里交叉编译，`cargo xwin`） |
| WebView2 Runtime | 151.0.4129.93 |
| 框架 | Tauri 2.11.5 / wry 0.55.1 / tao 0.35.3 / windows-rs 0.61.3 |
| 显示器 | DISPLAY1 1920×1080 @ (0,0) 主屏；DISPLAY2 1920×1080 @ (-1920,2)；缩放 100% |
| 采集时的会话状态 | **控制台会话处于锁屏**（前台窗口是 `LockApp`） |

关于锁屏：Win32 的桌面是可切换对象，锁屏显示的是 `WinSta0\Winlogon`，而本进程在
`WinSta0\Default`。`GetDC(NULL)` 取的是**调用线程所在桌面**的屏幕 DC，所以即使锁屏，
也能拿到 Default 桌面经 DWM 合成后的像素——先用 `scripts/probe-desktop.ps1` 验证了这一点
（放一个洋红色窗口，截屏取点，命中）。因此本次像素证据有效；但「肉眼看着对不对」这一条
仍建议解锁后补一眼（见 §6 未验证项）。

## 2. 方法：让它自证，而不是让它自述

一次性工具 `spike/webview-transparent/`（Tauri v2，一个 exe，一次跑一个 case，退出即回收）。
每个 case 都在真实桌面上造两层窗口：**垫底层**（四色象限，充当"用户的桌面"）+ **覆盖层**（被测对象）。
四条相互独立的外部证据：

1. **桌面合成像素**：`GetDC(NULL)` + `BitBlt` 抓覆盖层所在矩形的**合成结果**（DWM 之后）。
   采样点色值可反推 alpha 是否真的和下层混合了。
2. **覆盖层自拍**：`PrintWindow(PW_RENDERFULLCONTENT)` 抓窗口自己的内容。
   用来把「WebView2 没画」和「画了但没合成进桌面」分开——只看屏幕截图时这两种失败长得一样。
3. **命中测试**：`WindowFromPoint` + `GetAncestor(GA_ROOT)`，看顶层祖先是谁。
4. **真实鼠标**：`SendInput` 发一次真正的左键按下/抬起，然后读垫底层页面的回传计数。
   页面→宿主回传通道用 `location.hash` + `Window::url()`：
   Tauri **不会**把 `document.title` 同步到窗口标题（实测窗口标题恒为初始值），
   而读 URL 片段不需要 IPC 权限、不需要 capability 文件。

复跑：`bash spike/webview-transparent/scripts/run-spike.sh`（会打印判定表）。
原始报告在 `spike/out/reports/*.json`。

## 3. 结果矩阵

`L`=WS_EX_LAYERED，`T`=WS_EX_TRANSPARENT；基准色取自 `baseonly`（覆盖层隐藏）。

| case | L | T | 内容渲染 | 鼠标穿透 | 说明 |
|---|---|---|---|---|---|
| `veil` | 0 | 0 | ✅ 半透明正确混合 | ❌（对照组） | 透明窗口本身没问题 |
| `veil_ct` | 1 | 1 | ✅ | ✅ | **Tauri API 默认形态** |
| `disc` | 1 | 1 | ✅ 圆内实心、圆外透出桌面 | ✅ | **等价于虹膜的形态** |
| `disc_nolayered` | 0 | 1 | ✅ | ❌ | 手动剥掉 LAYERED 反而失去穿透 |
| `layer_lwa` | 1 | 1 | ✅ | ✅ | 补 `LWA_ALPHA` 也能跑（备用） |
| `anim` | 1 | 1 | ✅ 连续两帧不同 | ✅ | 分层窗口上 WebView2 **持续重绘** |
| `anim_nolayered` | 0 | 1 | ✅ | ❌ | 同上 |
| `opaque` / `opaque_ct` | 0/1 | 0/1 | ✅ | ❌/✅ | 不透明退路也可行 |
| `ring_region` | 0 | 0 | ✅ 洞内桌面、洞外纯黑 | ✅（洞内） | `SetWindowRgn` 挖洞退路，硬边 |
| `secondary` | 1 | 1 | ✅ | ✅ | DISPLAY2 上同样成立 |

关键采样（`disc`）：圆内 `(0,255,74)` = 覆盖层自拍值 → 覆盖层确实画上去了；
圆外 `(255,32,25)/(68,0,246)/(248,255,79)/(255,255,255)` **逐个等于**基准色 → 圆外是真的透明，
不是"黑底冒充透明"。`ring_region` 洞外采样 `(0,0,0)` → **纯黑不发光是能做到的**（亮度预算：休息页必须是一天里屏幕上最暗的东西）。

## 4. 三条实现要点

### 4.1 用默认形态就行，别自己剥样式

Tauri 的 `set_ignore_cursor_events(true)` 在 Windows 上加 `WS_EX_TRANSPARENT | WS_EX_LAYERED`
（见 tao `window_state.rs`），而 `transparent(true)` 走的是 DWM blur-behind 空区域那条老路。
两者叠加在本机**工作正常**，不要自作聪明去掉 `WS_EX_LAYERED`（实测那样会失去穿透）。

### 4.2 打穿之后谁在上面（必须处理的副作用）

穿透点击会**激活**下层窗口；被激活的窗口会被抬到同为 topmost 的覆盖层之上（实测 `anim`：
点击前前景是别的窗口，点击后垫底层到前景，随后截图里覆盖层消失）。垫底层已经是前景时不会（`disc`）。
=> 覆盖层可见期间必须**周期性重申置顶**（`SetWindowPos(HWND_TOPMOST, SWP_NOACTIVATE|NOMOVE|NOSIZE)`），
否则用户点一下桌面，虹膜/预告条就被压到下面去了。产品里这条同样适用于预告条。

### 4.3 分阶段切换穿透

`set_ignore_cursor_events` 是运行期可切的：
- **过场期（闭眼/睁眼那 1~2 秒）**：开穿透——用户不该被 1 秒动画打断手感；
- **休息期（星空页）**：关穿透——「不让人随手点掉」正是这一层的意义，长按结束由全局输入层处理；
- **预告条**：开穿透 + 重申置顶，且**不抢焦点**（`focusable(false)` → `WS_EX_NOACTIVATE` 已实测：
  点击穿透/不穿透都不改变前台窗口）。

## 5. 对设计的影响

1. 「虹膜盖住桌面再睁开」这条**不需要退路**：过场用透明的 Canvas2D 覆盖层即可
   （包络与进光量耦合的公式见 `docs/design.md` §6，纯函数、可单测）。
2. 退路仍然值得留一个**代码分支**（配置项 `transitions.iris.fallback = "opaque"`）：
   `ring_region` 证明「不透明 + 挖洞」也能盖住桌面并穿透，代价是硬边。
   万一某些机器/驱动上透明路径失效，切配置即可，不必改架构。
3. `theme_ready_timeout` 这类「绝不因主题卡住」的要求有了落地手段：页面用 `location.hash`
   主动报 `ready`，核心读 `Window::url()`；不依赖主题发 IPC，也不需要 capability。
4. **锁屏时也能采证**这条对开发很有利：CI/无人值守跑行为验证时不必解锁屏幕。
   （但仍不能替代一次肉眼验收。）

## 6. 没验证到的（诚实边界）

- **肉眼观感**：本次采集时机器锁屏，合成像素正确 ≠ 人眼看着舒服（闪烁、光标、边缘）。解锁后补一次目视。
- **DPI ≠ 100%**：本机两屏都是 100%。Per-Monitor-V2 下的坐标/`inner_size` 语义需要单独一轮。
- **长时间稳定性**：每 case 只跑了几秒。持续时间下的闪烁、DWM 重组成、显存占用没测。
- **帧节拍**：只证明「两帧不同」，没测帧率与抖动；M2 做虹膜时要用 `irisRadius` 的单测 + 实机观感一起看。
- **多显示器多窗口**：`secondary` 是"一个窗口放在副屏"，不是"每屏一个窗口"。后者是 M2 的事。
- **其它 topmost 对手**：本机有一个 Qt 应用会周期性占据 topmost 顶部（首轮调试时撞到过）。
  4.2 的重申策略能压住它，但"谁的 topmost 更 topmost"本质上是先到先得，需要重申。

## 7. 复现

```bash
cd spike/webview-transparent
cargo xwin build --target x86_64-pc-windows-msvc --offline   # 交叉编译（本机已验证）
bash scripts/run-spike.sh                                    # 跑 12 个 case 并打印判定表
# 单跑一个 case（会覆盖屏幕右下角 960×540 区域约 4 秒）：
#   %LOCALAPPDATA%\Temp\recoup-spike\recoup-spike-webview.exe --case disc --out <dir>
```

代码头注释里有每个 case 的设计意图与判定口径；`scripts/analyze.py` 里有判定算法。
