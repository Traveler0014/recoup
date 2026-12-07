# 喘息 / Recoup

记录连续工作时间，累积「休息债」，只在你确实休息过之后才减债。
程序在本地运行，不联网、不登录、不上传数据。

## 当前状态

M0 已完成。核心账本、配置、信号采集、原生控制平面、过场层与托盘均可用。
Windows 11 双屏实机验证过；Linux 上可以运行全部核心测试。

| 能力 | 状态 |
|---|---|
| 账本 / 调度 / 自适应 / 回放 / 周报 | 可用，165 个测试 |
| 配置：TOML、严格校验、来源追踪、热重载 | 可用 |
| 信号：idle、锁屏、显示器电源通知、全屏抑制 | 实机验证 |
| 原生控制平面：预告条、角落 HUD、`dim` 面 | 实机验证 |
| 过场层：跨屏透明置顶窗口、常驻透明、硬看门狗 | 实机验证 |
| 托盘、全局按键、跳过必须选理由 | 可用 |
| 主题：`none`、`dim` | 可用 |
| 主题：`image`、`html`、`video`、`process` | 未实现 |
| 评分（眼干 / 颈肩 / 精力）UI | 未实现 |

## 快速开始（Windows）

```powershell
# 1. 构建（在 Linux/WSL 上交叉编译，见 docs/how-to/build.md）
cargo xwin build -p recoup-app --release --target x86_64-pc-windows-msvc

# 2. 安装
$dest = "$env:LOCALAPPDATA\Recoup"
New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item "target\x86_64-pc-windows-msvc\release\recoup.exe" "$dest\recoup.exe" -Force

# 3. 生成配置
& "$dest\recoup.exe" config init

# 4. 自检：配置、数据库、信号、渲染逐项报告
& "$dest\recoup.exe" selftest

# 5. 启动窗口 + 托盘
& "$dest\recoup.exe" gui
```

默认配置会遮挡屏幕（`trusted_mode = false`）：预告 → 眨眼 → 压暗，休息时长只按
「你真的没在操作键鼠」来累计。想先量一周完全不干预的基线，把配置改成：

```toml
[policy]
trusted_mode = true    # 只记账，不遮挡
```

改完约 20 秒内生效，不需要重启。

## 文档

| 目标 | 文档 |
|---|---|
| 从零跑通一次 | [教程](docs/tutorial.md) |
| 构建 | [构建](docs/how-to/build.md) |
| 自检与信号验证 | [自检](docs/how-to/self-test.md) |
| 自用一周 | [自用一周](docs/how-to/run-a-week.md) |
| 排错 | [排错](docs/how-to/troubleshoot.md) |
| 命令与参数 | [命令参考](docs/reference/cli.md) |
| 配置键与热重载 | [配置参考](docs/reference/config.md) |
| 事件与数据库 | [事件参考](docs/reference/events.md) |
| 信号与证据级别 | [信号参考](docs/reference/signals.md) |
| 进程、窗口、线程、文件 | [运行时参考](docs/reference/runtime.md) |
| 设计取舍 | [设计说明](docs/explanation/design.md) |
| 身体模型（方案，尚未实现） | [身体模型](docs/explanation/body.md) |
| core 与触发器怎么拆（尚未实现） | [架构](docs/explanation/architecture.md) |
| 一次休息的完整流程 | [休息生命周期](docs/explanation/break-lifecycle.md) |
| 已拍板的决策 | [决策记录](docs/explanation/decisions.md) |
| WebView2 透明层验证 | [Spike](docs/explanation/spike-webview-transparent.md) |
| 文档约定 | [文档约定](docs/README.md) |

## 仓库结构

```
crates/core/    账本、配置、调度、存储、事件、回放、周报；不依赖 UI
crates/app/     Windows shell：信号、控制平面、WebView2 过场层、托盘、CLI
spike/          一次性验证工具：WebView2 透明置顶窗口
docs/           教程、操作指南、参考、说明
```

## 构建与测试

```bash
cargo test                 # Linux 上运行 core 与 app 的可移植部分
cargo clippy --all-targets -- -D warnings

# Windows 可执行文件（需要 cargo-xwin 与 clang）
cargo xwin build -p recoup-app --release --target x86_64-pc-windows-msvc
```

`crates/app` 的 Windows 依赖是 target-gated 的。Linux 上跑测试不需要 WebKit 或 GTK。

## 许可

未选择许可证，作者保留全部权利。
