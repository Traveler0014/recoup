# 架构

本文说明仓库现在怎么拆。命令、配置键和事件字段不在这里，见参考文档。

## 为什么拆成两层

机制要能在没有窗口的机器上测试。窗口技术可以换，已经写下的事件不能跟着改口径。
主题崩溃、WebView 崩溃、托盘失败都不能改账。

所以 `recoup-core` 不依赖 Tauri、WebView2 或 Win32。
`recoup-app` 采集事实、呈现状态、接收按键和托盘。

workspace 的 `default-members` 只有 `crates/core`。
`crates/app` 的 Windows 依赖按 target 打开，Linux 上的 `cargo test` 不编译窗口。
`spike/webview-transparent` 排除在 workspace 之外，不是产品的一部分。

## 边界

| crate | 依赖 | 做什么 |
|---|---|---|
| `recoup-core` | 无 UI | 事件、账本、调度、配置、存储、回放、周报、过场状态机 |
| `recoup-app` | core | 信号、原生控制平面、WebView2 过场层、托盘、命令行 |

core 不认识窗口句柄、托盘菜单和页面。
app 只能通过 core 的公开类型记账。

过场状态机 `OverlayMachine` 在 core 里，只看时钟，保证退出路径会睁眼。
建窗口、跑页面的是 app。

## core 的模块

| 模块 | 内容 |
|---|---|
| `clock` | 毫秒、系统时钟、测试用的假时钟 |
| `config` | schema、加载、校验、带来源的生效值 |
| `event` | 事件种类。事件里只放事实，信用不写进事件 |
| `ledger` | `reduce`：事件流到余额，纯函数 |
| `schedule` | `due`：现在该不该休息 |
| `engine` | 阶段、计时、证据划分，并把判定写成事件 |
| `store` | `events` 追加写，派生表可以重建 |
| `policy` | 按最近的跳过率降低阈值，只降不升 |
| `recover` | 启动时补上一次进程没收尾的会话和休息 |
| `replay` | 用假设的休息结果回放决策 |
| `report` | 按 `trusted_mode` 分段的周报 |
| `overlay` | 过场阶段。不画像素 |
| `suppress` | 前台窗口算不算「别打扰」 |
| `layout` | 预告条和 HUD 落在哪块屏 |
| `theme` | 主题没就绪时，谷底是延长还是降级 |

没有 `sample`、`body`、`sim`、`fold`，也没有单独的 triggers crate。

## 一次采样

app 大约每秒调用一次 `Engine::tick`。
引擎读信号，推进离席、会话和进行中的休息，再问 `due`。
命中就写 `BreakScheduled`，阶段进入预告。

页面不参与判定。
`Enter` 和 `Exit` 由 app 在「过场结束、不需要过场、超时」三者之一发生时通知引擎。
`recoup run` 没有页面，这两个阶段立刻完成。

事件追加之后，余额由 `ledger::reduce` 从整段事件流重算。
引擎自己记最近一次结算时刻，用来挡住连环提醒。
它不用可能还没刷新的账本快照。

一次休息从命中到结算的阶段，见 [一次休息的生命周期](break-lifecycle.md)。

## 未定

下面这些没有对应的类型或测试，不作为当前架构：

- 用六项身体储备替换欠债账本。
- 单独的触发器 crate，以及「每一拍只说一句」。
- 不遮挡的休息表面，托盘上的续水和倒茶。

要做的话，先改代码和测试，再写文档。
在那之前，行为以 [设计说明](design.md) 为准。
