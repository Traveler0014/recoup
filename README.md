# 喘息 / Recoup

**不是提醒器，是记账器。**

连续工作会累积"休息债"；关掉界面不等于义务解除，债只有**被验证的真实休息**才能还。
三层休息（微 / 短 / 长）用三种不同的义务区分开，跳过必须付"选一个理由"的代价。
本地运行，无网络、无账号、无遥测。

## 状态

M0 已完成并在一台双屏 Windows 11 机器上实测通过：

| 能力 | 状态 |
|---|---|
| 账本 / 调度 / 自适应 / 回放 / 周报（`recoup-core`） | ✅ 160 个测试 |
| 配置（TOML 严格 schema + 生效值来源追踪 + `config init`） | ✅ |
| 信号采集（idle / 锁屏 / 显示器电源通知 / 全屏抑制） | ✅ 实机可用 |
| 控制平面（**原生** Win32+GDI：预告条 / 角落 HUD / `dim` 面） | ✅ 实机像素级验证 |
| 过场层（跨屏透明置顶窗口 + 常驻 alpha=0 + 硬看门狗） | ✅ 眨眼 p50 1ms、看门狗兜底实测 |
| 托盘（暂停仍记账 / 推后 / 跳过必须选理由）与全局按键 | ✅ |
| 主题：`none` / `dim` | ✅ |
| 主题：`image`（图片 + 压暗系数） | ⛔ 未做 |
| 主题：`html`（星空页等） | ⛔ 计划在 M2 |

## 构建与测试

```bash
cargo test                 # core + app 的 Linux 侧测试（默认成员，无需 Windows 工具链）
cargo clippy --all-targets -- -D warnings

# Windows 可执行文件（在 Linux/WSL 上交叉编译，需要 cargo-xwin + clang）
cargo xwin build -p recoup-app --release --target x86_64-pc-windows-msvc
```

`crates/app` 的 Windows 依赖是 target-gated 的，所以 Linux 上跑测试**不需要** WebKit/GTK。

## 命令行

```
recoup selftest                 环境、配置、DB、各信号是否可取（含原始诊断）
recoup config check|init        配置校验 / 生成带注释的默认配置
recoup run [--config PATH]      无窗口后台记账（最安静）
recoup gui   [--config PATH]    窗口 + 托盘 + 全局按键
recoup watch                    信号实时流（验锁屏链路：按一次 Win+L）
recoup report [--json]          周报：按模式分段 + A1/A2/A3 判定 + 数据质量
recoup replay [--demo] [--assume done|skip|away]   决策时间线（调参用）
recoup preview [--preview bar|hud|dim|blink|full]  dev：绕抑制强行预览（不记账）
recoup bench [--runs N] [--kill-mid-blink|--stall] 眨眼延迟分布 / 故障注入
```

## 仓库结构

```
crates/core/          # 无 UI 依赖：事件账本（纯函数）、SQLite、配置、调度、自适应、回放、周报、过场安全状态机
crates/app/           # Windows shell：信号采集、原生控制平面、WebView2 过场层、托盘、全局按键、CLI
crates/app/web/       # 主题页面（hud / iris）；声明式主题不走这里
spike/webview-transparent/   # 一次性验证工具：WebView2 透明置顶 click-through 窗口
docs/                 # 设计、配置、决策、验收、用户指南、spike 结论
```

## 设计要点（详见 `docs/design.md`）

- **账本 > 覆盖层**：债是唯一事实，界面只是呈现。
- **事件日志为主**：`events` 表 append-only，其余表都是可重建的物化视图——策略改了可以重算历史。
- **核心不依赖主题**：主题挂了、超时了，休息照常、记账照常。
- **控制平面用原生窗口**（预告条/HUD/`dim`），不依赖 WebView2 运行时；只有 `html` 主题才用它。
- **过场层永远不许把屏幕留在黑屏上**：所有退出路径都有规格化的收敛，外加与 WebView 无关的硬看门狗。

## 许可

未选择许可证（作者保留全部权利）。需要开源时补一个。
