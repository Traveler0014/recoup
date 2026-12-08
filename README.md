# 喘息 / Recoup

本地运行的身体模型。六项内部储备按在场、离开和做功演进，触发器决定何时说一句话。
程序不联网、不登录、不上传数据。

## 当前状态

身体模型的 core、五个插件和临时试跑页可以跑。
Windows 窗口壳还没接上采样，`recoup` 会说明并退出。旧的过场层源文件留在 `crates/app`，不参与编译。

| 能力 | 状态 |
|---|---|
| 演进、做功、折叠、事件日志 | `recoup-core`，默认测试覆盖 |
| 五个插件、链式遍历、表面和修复计时 | `recoup-triggers`，不依赖窗口 |
| 试跑页：内部数值、样本、做功、debug 记录 | `cargo run -p recoup-demo`，Windows 和 Linux 都能开 |
| 窗口采样、托盘、休息表面 | 未接线 |

## 快速开始

需要 Rust 1.85 或更新（锁文件里的依赖使用 edition 2024）。Windows 上编 `rusqlite` 需要本机的 C 编译器。

```powershell
cargo run -p recoup-demo -- --debug
```

```bash
cargo run -p recoup-demo -- --debug
```

浏览器打开 `http://127.0.0.1:8732/`。页上的六个数只给这次核对用，产品界面不会画它们。
按钮改的是键鼠、亮屏、锁屏、全屏和时间，以及喝水、倒茶、接受提示、姿势切换和点完成。
`--debug` 或页上的 debug 开关把每次数值变化追加到数据目录里的 `debug.jsonl`。
默认目录是当前工作目录下的 `recoup-demo-data/`（`body.sqlite` 和 `debug.jsonl`）。

## 文档

教程、操作指南和参考说的是现在能跑的 core、五个插件和试跑页。窗口壳、各场景下改不改返回，以及键路径，还没做。当前能跑的入口是上面的试跑页。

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
| 身体模型 | [身体模型](docs/explanation/body.md) |
| core 与触发器怎么拆 | [架构](docs/explanation/architecture.md) |
| 一次休息的完整流程 | [休息生命周期](docs/explanation/break-lifecycle.md) |
| 已拍板的决策 | [决策记录](docs/explanation/decisions.md) |
| WebView2 透明层验证 | [Spike](docs/explanation/spike-webview-transparent.md) |
| 文档约定 | [文档约定](docs/README.md) |

## 仓库结构

```
crates/core/      样本、身体、演进、做功、折叠、事件日志；不依赖 UI
crates/triggers/  五个插件、链式遍历、表面和修复计时；只依赖 core
crates/demo/      临时试跑页。Windows 和 Linux 用同一条命令
crates/app/       窗口壳。源文件还在，入口尚未接线
docs/             教程、操作指南、参考、说明
```

## 构建与测试

```bash
cargo test
cargo run -p recoup-demo -- --debug
```

`cargo test` 默认跑 core、触发器和试跑宿主，不编窗口壳。

## 许可

未选择许可证，作者保留全部权利。
