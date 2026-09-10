# 喘息 / Recoup · 配置与主题接口规范

> **核心 = 自适应的休息系统**；过场动效、休息期间的展示（网页 / 静态图 / 视频 / 其它形式）
> 一律是可插拔的**主题**。核心逻辑不依赖任何具体页面元素，主题通过明确接口接入。
> 机制原则见 `docs/design.md` §2。

## 1. 分层

```
┌──────────────────── core（引擎，无 UI 依赖）────────────────────┐
│ triggers/scheduler · ledger（账本） · policy（自适应）           │
│ verification（离席/输入信号） · interaction（全局输入层）        │
│ session store（SQLite） · config loader（纯文件 + 热重载）       │
└──────────────────────────┬─────────────────────────────────────┘
        phase events / verdicts  ↕  requests / hints / hydrate
┌──────────────────────────┴─────────────────────────────────────┐
│ themes（主题包）：declarative(dim/image/video/none) · html · process │
│ transitions（过场）：iris · fade · none                          │
└────────────────────────────────────────────────────────────────┘
```

### 三条铁律

1. **核心不依赖主题。** 任何槽位都可以是 `none`。主题缺失 / 崩溃 / 超时 / 卡死时，核心降级（记录 `theme_timeout`）并继续完成休息、验证与记账。**主题全挂掉，账本依然正确。**
2. **主题只能"请求"，核心只能"裁定"。** `done / skip / partial` 永远由核心依据**自己的证据**（已耗时、真实离席时长、锁屏、显示器电源）判定。网页元素、按钮点击、回调返回值、主题的自我声明都**不是**事实来源。→ 这就是"操作不依赖特定页面元素"的结构性保证。
3. **输入永远归核心所有。** 预告、推后、长按结束、"跳过必须选理由"、应急出口，全部由核心的全局输入层实现。**任何主题（哪怕是一张不会动的静态图）自动获得全部交互**，不需要写一行代码。

## 2. 阶段与生命周期（核心驱动，主题被动接收）

```
pre_announce ──► enter(过场) ──► rest(展示) ──► exit(过场) ──► settle(记账/汇报)
   ↑可推后         T-20s 预告后      核心计时，主题只呈现      谷底切回          outcome
```

- **计时权在核心**。主题可选地发 `rendered` 表示"首帧已就绪"，核心收到后立刻开始计时；否则等 `theme_ready_timeout`（配置项）后照常开始——**绝不因主题而卡住**。
- **过渡期与展示期是独立槽位**：`transition_in/out` 与 `present` 分开配置，所以"虹膜 + 任意展示"、"淡入 + 虹膜"这类组合都成立。
- 阶段名固定这四个 + `settle`；主题可以只关心其中一个（`wants` 里声明）。

## 3. 主题 = 一个目录（用户可丢进去）

```
%APPDATA%\recoup\themes\starlit\      ← 用户主题（同名覆盖内置）
  theme.toml
  index.html
  assets/…
内置：<exe 同目录>\themes\starlit\
```

```toml
# theme.toml —— 主题清单（声明式优先；只有复杂主题才写代码）
name        = "starlit"
kind        = "html"        # html | image | video | dim | none | process
api         = 1             # 主题协议版本；核心不兼容时拒绝并报错
entry       = "index.html"  # html: 相对路径；process: 命令行
wants       = ["phase", "tick", "focus", "pre_announce", "input_hints"]
own_hud     = false         # false = 用核心的极简 HUD（一行字 + 理由选择器）
params      = { exposure = 1.0, star_mag_limit = 6.0 }
```

## 4. 核心 ↔ 主题 协议（一套消息，两种传输）

- **html 主题**：核心注入 `window.recoup`（`recoup.on(handler)` / `recoup.send(msg)`），等价于 `postMessage`。
- **process 主题**：任意语言/脚本，**stdin/stdout 各一行 JSON（JSON Lines）**；stderr 进日志。
- **declarative 主题**（`dim/image/video/none`）：不参与协议，由核心直接渲染。

**Host → Theme**

| 消息 | 时机 | 载荷 |
|---|---|---|
| `hello` | 主题加载后一次 | `api`、`break{tier,duration_ms,min_ms,enforce}`、`inputs{focus:{x,y}, screens:[…]}`、`state{water,streak,debt_s}`、`params` |
| `phase` | 每次阶段切换 | `phase`、`at_ms` |
| `tick` | 默认 1Hz（可配） | `elapsed_ms`、`remaining_ms`、`away_ms`、`paused`、`pause_reason` |
| `notice` | 事件 | `kind: skip_denied / postponed / away_paused / theme_timeout / config_reloaded`、`text` |
| `verdict` | 回应 `request` | `action`、`granted`、`why` |
| `farewell` | settle 前 | `outcome`、`actual_s`、`away_s`、`water`、`streak` |

**Theme → Host**（全部可选）

| 消息 | 语义 | 核心行为 |
|---|---|---|
| `ready` | 主题就绪 | 无 |
| `rendered` | 首帧已渲染 | 允许立刻开始计时 |
| `request{action:end\|postpone\|skip, reason?}` | 主题请求结束/推后/跳过 | **核心裁定**：未达标 → `denied`；达标 → 执行 |
| `hydrate{ml}` | 记一次喝水 | 写库（去抖动、去重） |
| `hint{text}` | 想把一行字交给核心 | 走核心 HUD/通知（主题没有 HUD 也能提示） |
| `log{level,msg}` | 日志 | 落盘 |
| `done` | 主题自己的退场动效演完了 | 核心推进到 `settle` |

**关键性质**：一个不监听任何事件、不发送任何消息的主题（= 静态图片）在功能上**完全可用**；未实现的回调不构成功能缺失。

## 5. 配置：`config.toml`（纯文件，唯一事实源）

路径：`%APPDATA%\recoup\config.toml`（`--config <path>` 可覆盖）。**严格 schema**：未知键直接报错（不静默兜底），`recoup config check` 打印生效配置与来源。

```toml
[general]
autostart   = true
data_dir    = "~/.local/share/recoup"   # sqlite + csv + logs
on_top_all_monitors = true
theme_ready_timeout = "800ms"

[ledger]                     # 账本：核心不变量
base_interval = "30m"        # 基础工作间隔
debt_cap      = "5m"         # 债的上限：与"一次长休息能还清的量"对齐
carry_over    = true

[policy]                     # 自适应
adapt           = true
on_high_skip    = "shorten"  # 跳过率高 → 降门槛（缩短间隔/时长），不是加惩罚
escalate_after  = 2          # 才连续跳过 N 次后才轻微加时
escalate_step   = "15s"
escalate_cap    = "60s"
trusted_mode    = true       # true = 只记账不阻拦；false = 短休息不可秒关

[[breaks]]                   # 三层结构（可增删任意条）
tier            = "micro"
when            = { every = "30m" }
duration        = "20s"
enforce         = "none"     # none | hold_key | away
present         = "dim"      # → [themes.dim]
transition_in   = "none"

[[breaks]]
tier            = "short"
when            = { work_continuous = "50m" }
duration        = "90s"
min_duration    = "40s"
enforce         = "hold_key"
present         = "starlit"
transition_in   = "iris"
transition_out  = "iris"

[[breaks]]
tier            = "long"
when            = { debt_over = "2h", natural_pause = true }
duration        = "5m"
enforce         = "away"        # 计时只在真实离席时走
require_away    = "4m"
present         = "starlit"
transition_in   = "iris"
transition_out  = "iris"
hydrate         = { prompt = true, goal = 8 }

[inputs]                     # 离席验证信号（Windows）
away             = ["idle", "session_locked", "display_off"]   # 强信号：永远成立
downrank         = ["audio_playing", "fullscreen_video"]       # 弱信号：只降置信度，不否决
idle_threshold        = "15s"   # 判"离席"的空闲阈值
break_idle_threshold  = "8s"    # 休息窗口内判"输入已停"的阈值（比离席松：靠在椅背上不动也算）

[interaction]                # 全局输入层：与主题无关，任何主题都自动获得
pre_announce     = "20s"
postpone         = { key = "F8", duration = "5m", max_consecutive = 3 }
hold_dismiss     = { key = "Space", hold = "1200ms" }
emergency        = "Ctrl+Alt+Shift+X"     # 任何时刻可用，记为跳过
skip_reason      = "always"               # always | after:N | off
reasons          = ["开会", "deadline", "正想到关键处", "就是不想"]

[hud]                        # 核心兜底 HUD（主题 own_hud = true 时自动隐藏）
enabled  = true
fields   = ["timer_light_au", "away", "water"]
corner   = "bottom-right"
opacity  = 0.35

[transitions.iris]
blink        = "150ms"       # 前置一次真实眨眼
close        = "600ms"
open         = "900ms"
feather      = 0.18
light_coupling = true        # alpha = 1 − (r/span)²
reduced_motion = "dip"

[themes.dim]                 # 声明式主题，零代码
kind = "dim"
amount = 0.3

[themes.starlit]
kind = "html"
entry = "themes/starlit/index.html"
params = { exposure = 1.0, frame = "porthole" }   # porthole | local-sky
```

**层级**：内置默认 → 用户 `config.toml` → `[themes.<name>]` 覆盖主题自身的 `theme.toml` → 命令行参数。
**热重载**：纯文件配置监听改动，能热更的（间隔、主题、参数、交互键位）热更；需要重启的（窗口模式、自启）在 `config check` 里注明。

## 6. 职责边界表

| 事项 | 核心 | 主题 |
|---|---|---|
| 何时提醒、休多久、债怎么还 | ✅ | ✖ |
| done/skip/partial 的判定 | ✅ | 只能请求 |
| 全局键位（推后/长按结束/应急/理由） | ✅ | 只能渲染提示 |
| 离席验证、喝水记账 | ✅ | 只能发 `hydrate` |
| 过场动效 | 提供 `iris/fade` 内置，可被替换 | 也可自己实现 |
| 休息期间显示什么 | ✖（只提供窗体与焦点等信息） | ✅ |
| 提示文案 | 兜底 HUD | ✅（`hint` 可交给核心） |

## 7. 默认组合 = 用户上一轮认可的方向

`micro → dim（整屏压暗，无任何可关元素）`；`short/long → iris 过场 + starlit 星空页 + 核心 HUD 一行字`；`long` 要求真实离席。
这些只是**默认值**，全部可在 `config.toml` 里换掉——包括把 `starlit` 换成一张静态 PNG（`kind="image"`），核心行为不变。

## 8. M0 收敛要求（据此排序工作）

M0 必须做到 **core + `none`/`image` 主题 + 全局输入层** 就能端到端跑通：账本、触发、覆盖层（可以只是 dim）、长按结束、理由选择、离席计时、SQLite 落盘。
**页面的精致程度在 M0 里权重为零**；虹膜过场与星空页属于 M2。

## 9. 默认值（都在配置里，不要写死）

1. `trusted_mode`：默认 `true`（只记账不阻拦）；自用实验期建议前 2 天 `true`（基线）、后 5 天 `false`（干预）。
2. 默认帧 `frame = "porthole"`（永远有星空、永远诚实）。
3. 时长表达：`timer_light_au` 只用于 ≥2 分钟的层，短层用纯秒数。
4. 喝水：并入长休息（少一个节律就少一个被机械化的对象）。
