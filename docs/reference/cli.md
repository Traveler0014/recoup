# 命令参考

## 通用规则

配置文件解析顺序：

1. `--config PATH`
2. `%APPDATA%\recoup\config.toml`（Windows）
3. `$XDG_CONFIG_HOME/recoup/config.toml`
4. `$HOME/.config/recoup/config.toml`

所有子命令都会启动显示器电源通知线程。该线程只创建消息窗口，不写文件。

`preview`、`bench`、`warmup` 只在 Windows 上注册。`--help` 不列出它们。

退出码：

| 码 | 含义 |
|---|---|
| 0 | 成功 |
| 1 | `config check --strict` 发现警告 |
| 2 | 配置错误、参数错误、文件打不开 |

## `selftest`

```
recoup selftest [--config PATH]
```

检查配置、数据库、信号、WebView2、显示器、首帧耗时、眨眼延迟和电源请求。
会另起子进程运行 `warmup` 与 `bench`，并在 `%TEMP%` 写临时结果文件。

判读方法见[自检](../how-to/self-test.md)。

## `config`

```
recoup config check [--strict] [--dump-effective] [--config PATH]
recoup config init  [--config PATH]
```

`check`：

- 打印每个键的生效值与来源。
- 诊断格式为 `文件:行:列 键路径: 消息`。
- `--strict` 把警告升级为退出码 1。
- `--dump-effective` 只打印生效值，便于回读。

`init`：

- 生成带注释的默认配置。
- 目标文件已存在时拒绝覆盖，退出码 2。
- 会自动创建父目录。

## `report`

```
recoup report [--json] [--config PATH]
```

读取 `data_dir\recoup.sqlite`，按 `trusted_mode` 变化分段，输出：

- 债的峰值、被清空次数、清空时是否伴随离席。
- 跳过次数、理由分布、系统路径次数。
- 强证据与弱证据离席。
- 最长连续未有效休息时长。
- 推后、长按结束、抑制次数。
- A1 / A2 / A3 判定。
- 数据质量：区间重叠被拒、主题超时、会话边界、配置重载。

## `water`

```
recoup water [--ml N] [--config PATH]
```

写入一条 `hydration` 事件，并打印今天的累计量。默认 250 ml。
这是目前唯一的喝水记账入口。

## `replay`

```
recoup replay [--demo] [--hours N] [--assume done|skip|away] [--config PATH]
```

按当前配置回放决策时间线。

- 不带 `--demo`：读取真实事件库。
- 带 `--demo`：使用脚本化的一天，不读数据库。
- `--hours`：回放窗口，默认 8 小时。
- `--assume`：假设每次休息的结果，默认 `done`。

## `run`

```
recoup run [--config PATH]
```

无窗口运行，采集信号并写数据库。

- 进入和退出过场立即完成，不建任何窗口。
- 每 20 秒检查配置修改。
- 每 5 分钟按最近 24 小时跳过率重算自适应阈值。
- `Ctrl+C` 直接结束，不执行退出结算。

## `watch`

```
recoup watch [--config PATH]
```

打印信号与事件的实时流。用于验证锁屏、显示器电源和抑制链路。
不写数据库。

## `gui`

```
recoup gui [--config PATH]
```

窗口 + 托盘 + 全局按键。需要 Windows 和 WebView2 Runtime。

启动时：

1. 校验配置。有错误则退出码 2。
2. 创建数据目录并打开数据库。
3. 根据 `general.autostart` 写入或删除 `HKCU` 启动项。
4. 创建 HUD、覆盖层和过场层窗口。
5. 启动托盘、全局按键、tick 线程、看门狗和置顶保持线程。

退出：

- 托盘「退出」会结算进行中的休息并关闭会话。
- `Ctrl+C` 或强杀进程不会。

## `preview`

```
recoup preview [--preview bar|hud|dim|blink|full] [--seconds N]
               [--fill] [--facts] [--config PATH]
```

绕过调度和抑制，直接显示控制平面或过场层。不写账本事件。

- `--seconds`：持续时间，范围 3 到 120。
- `--fill`：用不透明色块代替设计值，用于确认位置和尺寸。
- `--facts`：打印控制窗口的可见性、矩形、扩展样式和分层 alpha。

## `bench`

```
recoup bench [--runs N] [--out PATH] [--layer off]
             [--kill-mid-blink | --stall] [--config PATH]
```

测量眨眼延迟分布、常驻层 CPU 与内存。

- `--layer off`：不建过场层，作为对照。
- `--stall`：页面画出全黑后停止上报，用于验证宿主看门狗。
- `--kill-mid-blink`：杀掉 WebView2 渲染进程，测恢复能力。
- `--out`：结果文件，默认 `%TEMP%\recoup-bench.json`。

结果字段：

| 字段 | 含义 |
|---|---|
| `blink_p50_ms` / `blink_p95_ms` | 得到指令到首个暗帧 |
| `startup_cpu_pct` | 启动后 2 秒的平均 CPU |
| `idle_cpu_pct` | 稳态空闲 CPU |
| `working_set_mb` | 宿主进程工作集 |
| `webview2_mem_mb` | WebView2 子进程工作集合计 |
| `primary_trough_px` / `secondary_px` | 谷底时的屏幕采样 |
| `watchdog_fired_ms` | 看门狗触发时刻（仅故障注入） |
| `recovered_ms` | 屏幕恢复时刻（仅故障注入） |

## `warmup`

```
recoup warmup [--out PATH]
```

内部命令。创建 HUD 窗口，等待首帧，把耗时写入文件后退出。
`selftest` 用它测量冷启动首帧，不面向日常使用。
