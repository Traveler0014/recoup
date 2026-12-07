# 配置参考

配置文件是一个 TOML 文件。程序按 schema 校验每个键，并为每个生效值记录来源。

## 文件位置

1. `--config PATH`
2. `%APPDATA%\recoup\config.toml`
3. `$XDG_CONFIG_HOME/recoup/config.toml`
4. `$HOME/.config/recoup/config.toml`

`recoup config init` 生成带注释的默认配置。`recoup config check` 打印每个键的生效值与来源。

## 值格式

| 类型 | 写法 | 示例 |
|---|---|---|
| 时长 | 字符串 | `"30s"`、`"5m"`、`"1h30m"`、`"800ms"` |
| 分数 | 字符串 | `"1/60"`、`"1/2"` |
| 布尔 | TOML 布尔 | `true`、`false` |
| 字符串列表 | TOML 数组 | `["a", "b"]` |

时长解析规则：

- `ms`、`s`、`m`、`h` 可组合。
- `breaks[].duration`、`min_duration`、`require_away`、`min_credit` 不接受毫秒。
- `general.theme_ready_timeout`、`transitions.*`、`hold_dismiss.hold` 接受毫秒。

## `[general]`

| 键 | 默认 | 说明 | 生效 |
|---|---|---|---|
| `autostart` | `false` | 开机自启。`gui` 启动时写或删 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Recoup` | 下次 `gui` 启动 |
| `data_dir` | `"~/.local/share/recoup"` | SQLite 所在目录。`~` 展开为 `HOME` 或 `USERPROFILE` | 启动时 |
| `on_top_all_monitors` | `true` | 覆盖层是否铺满整个虚拟桌面。`false` 时只铺主屏 | 下次建窗；原生 dim 面即时 |
| `theme_ready_timeout` | `"800ms"` | 主题首帧等待上限 | 下次建窗 |

## `[ledger]`

| 键 | 默认 | 说明 |
|---|---|---|
| `base_interval` | `"30m"` | 会加载，并出现在 `selftest` 里。当前调度不读它。触发间隔看 `[[breaks]].when` |
| `debt_cap` | `"5m"` | 债的上限 |
| `carry_over` | `false` | 债是否跨天结转。`false` 时跨天清零 |
| `accrue_per_work` | `"1/60"` | 每工作 1 秒累积的债 |
| `repay_high` | `"1/1"` | 强证据的偿还比例 |
| `repay_medium` | `"1/2"` | 弱证据的偿还比例 |
| `utc_offset_min` | `0` | 本地时区偏移，决定「今天」的边界。北京时间填 `480` |
| `credit_self_initiated` | `true` | 计划外离席是否还债 |
| `self_initiated_min` | `"2m"` | 计划外离席的最短记账时长 |

信用公式：

```
credit = min(
  away_s × repay(confidence) + (accepts_idle ? idle_s × repay_medium : 0),
  actual_s × repay_high
)
```

多还的部分不结转。`debt = max(0, debt - credit)`。

## `[policy]`

| 键 | 默认 | 说明 |
|---|---|---|
| `adapt` | `true` | 是否按最近 24 小时跳过率降阈值 |
| `on_high_skip` | `"shorten"` | `shorten` = 降阈值；`hold` = 不降 |
| `escalate_after` | `2` | 连续跳过多少次后开始加时 |
| `escalate_step` | `"15s"` | 每次加时长度 |
| `escalate_cap` | `"60s"` | 加时上限 |
| `trusted_mode` | `false` | `false` = 会遮挡屏幕；`true` = 只记账不遮挡 |
| `grace_after_suppression` | `"60s"` | 退出全屏或演示后的免打扰时间 |
| `grace_after_session_start` | `"60s"` | 会话开始后的免打扰时间 |

`trusted_mode` 只改变呈现，不改变记账：

- `false`（默认）：微休息压暗 25%，短休息和长休息眨眼后进入暗场，长休息要求离席。
- `true`：不眨眼、不压暗、不显示覆盖层。预告条和休息期间的 HUD 仍在。想先量一周自然行为当基线时用它。没有遮挡时人通常不会离开，休息就拿不到证据，看到的只有计数器。

自适应缩放范围是 `1/2` 到 `1`。它只缩短间隔，不延长。

## `[inputs]`

| 键 | 默认 | 说明 |
|---|---|---|
| `away` | `["idle", "session_locked", "display_off"]` | 启用的离席信号。删除某一项即忽略该信号 |
| `suppress` | `["fullscreen", "busy_fullscreen", "presentation"]` | 这些状态下不弹提醒。工作仍记账 |
| `idle_threshold` | `"15s"` | 判定「人不在」的空闲阈值 |
| `break_idle_threshold` | `"8s"` | 休息窗口内判定「输入已停」的阈值 |
| `session_gap` | `"30m"` | 无输入超过该时长视为会话结束 |

`away` 只接受 `idle`、`session_locked`、`display_off`。`idle` 是弱证据：

- 弱证据只还债，不清零「连续未有效休息」。
- 锁屏和显示器关闭是强证据，可以清零。

`suppress` 不是离席。抑制期间不弹提醒，已经打开的离席窗口会丢掉，也不清债。

`busy_fullscreen` 可以通过校验，但采集不会写出这个原因。写上它等于这一项永远不会命中。当前会写出的是 `fullscreen`、`presentation`，以及托盘暂停产生的 `user_paused`。`user_paused` 不能写进这个列表，它不是配置项。

## `[interaction]`

| 键 | 默认 | 说明 |
|---|---|---|
| `pre_announce` | `"20s"` | 预告条提前出现的时间 |
| `postpone.key` | `"F8"` | 推后键 |
| `postpone.duration` | `"5m"` | 一次推后多久 |
| `postpone.max_consecutive` | `3` | 连续推后上限。超过后忽略推后 |
| `hold_dismiss.key` | `"Space"` | 长按结束键 |
| `hold_dismiss.hold` | `"1200ms"` | 长按多久算结束 |
| `emergency` | `"Ctrl+Alt+Shift+X"` | 应急出口 |
| `reasons` | `["开会", "deadline", "正想到关键处", "就是不想"]` | 跳过理由 |

按键写法：

- 单键：`F1` 到 `F24`、`Space`、`Tab`、`Enter`、`Esc`、字母、数字。
- 组合键：`Ctrl+Alt+Shift+X`。支持 `Ctrl`、`Alt`、`Shift`。

无法解析时使用默认键，并在控制台打印提示。
按键只在启动时读取，热重载不更新。

跳过必须带理由。托盘会为每个 `reasons` 项生成一个菜单项。不存在无理由的用户入口。

旧版的 `interaction.skip_reason` 已移除。旧配置里如果还有这一项，会产生未知键警告，可以删除。

## `[hud]`

| 键 | 默认 | 说明 |
|---|---|---|
| `enabled` | `true` | 是否显示 HUD |
| `during_work` | `false` | 工作期间是否常驻显示。默认只在休息期间显示 |
| `fields` | `["credit", "away", "water"]` | 显示字段：`credit`、`away`、`debt`、`unrested`、`water` |
| `corner` | `"bottom-right"` | `bottom-right`、`bottom-left`、`top-right`、`top-left` |
| `opacity` | `0.35` | HUD 整窗不透明度 |

`fields` 影响原生 HUD。`credit` 显示的是**按证据算出的信用**（「已计入 45s / 需 90s」），
不是计时器读数；两者在人在键鼠前时会分叉。

## `[[breaks]]`

可以定义一层或多层。省略整个 `[[breaks]]` 时使用内置三层：micro、short、long。
同一份配置里 `tier` 必须唯一。

自己写了 `[[breaks]]` 之后，表里的数字只在「没写整个数组」时成立。
手写的一项里，没写的 `when.*` 就是没有这条触发条件，不会继承内置层的条件。
`duration`、`min_duration`、`min_credit` 会按同名 `tier` 继承内置值。
`enforce` 缺省是 `none`，`present` 和两个过场缺省是 `none`，`require_away` 缺省是 0，`natural_pause` 缺省是 `false`。
只写 `tier = "long"` 不会得到内置的长休息。

| 键 | 默认（micro / short / long） | 说明 |
|---|---|---|
| `tier` | `micro` | `micro`、`short`、`long` |
| `when.every` | `"30m"` / 无 / 无 | 与 `unrested_s` 比较 |
| `when.work_continuous` | 无 / `"50m"` / `"120m"` | 与 `current_streak_s` 比较 |
| `when.debt_over` | 无 / 无 / 无 | 与 `debt_s` 比较 |
| `when.natural_pause` | `false` / `false` / `true` | 是否要求落在自然停顿点 |
| `duration` | `"30s"` / `"90s"` / `"5m"` | 计划时长 |
| `min_duration` | `"25s"` / `"40s"` / `"60s"` | 达标门槛 |
| `enforce` | `none` / `hold_key` / `away` | 呈现与关闭成本 |
| `accepts_idle` | `true` / `true` / `false` | 是否采信 idle 弱证据 |
| `min_credit` | `"12s"` / `"20s"` / `"240s"` | 清零 `unrested_s` 所需信用 |
| `require_away` | `0` / `0` / `"240s"` | 有效休息所需离席时长 |
| `present` | `dim` / `dim` / `dim` | 休息时使用的主题 |
| `transition_in` / `transition_out` | `none` / `iris` / `iris` | 进入和退出过场 |
| `hydrate.prompt` | `false` | 保留键，当前无 UI |
| `hydrate.goal` | `8` | 每日喝水目标杯数，显示在 HUD |

计时规则：

- 只有 `Rest` 阶段累计休息时长；`Enter` / `Exit` 过场不计。
- `enforce = hold_key` 或 `away`（遮挡层）在「人在键鼠前」时**暂停计时**，
  HUD 显示「在键鼠前，不计入」。`enforce = none`（微休息）照常走完，但信用仍按证据算。
- 遮挡层如果在键鼠前耗满一整个 `duration` 还没拿到任何证据，按 `partial` 收工，
  不会一直挂在屏幕上。

调度规则：

- 字段清零：`unrested_s` 在任何有效休息或会话边界清零；`current_streak_s` 只在
  short / long 的有效休息或会话边界清零（微休息不清零）；`debt_s` 只被信用削减。
- 优先级固定为 `long > short > micro`。
- 同一时刻只允许一次休息。
- 跳过率过高时，阈值只会缩短，不会延长。
- 连续跳过超过 `escalate_after` 后，休息时长按 `escalate_step` 增加，最多增加 `escalate_cap`。

## `[transitions]`

| 键 | 默认 | 说明 | 生效 |
|---|---|---|---|
| `enabled` | `true` | 是否创建常驻过场层。关掉只去掉眨眼，覆盖层仍在 | 启动时 |
| `blink` | `"180ms"` | 收拢时长 | 即时 |
| `max_trough_extension` | `"800ms"` | 主题未就绪时允许的额外等待，也用作看门狗余量 | 即时 |

`transition_in` / `transition_out` 的枚举是 `none`、`iris`、`fade`。
呈现只把 `none` 当成不过场。`iris` 和 `fade` 走同一条眨眼。没有单独的淡入淡出。

本节其余键自由接受，不产生未知键警告。

## `[themes]`

开放段。当前只实现 `kind = "dim"`：

```toml
[themes.dim]
kind = "dim"
params = { amount = 0.25 }
```

内置主题名：

| 名称 | 状态 |
|---|---|
| `none` | 可用 |
| `dim` | 可用。不写 `[themes.dim]` 时，micro 取 0.25，short / long 取 0.85。写了这段又没给 `amount` 时，各层都按 0.85 |
| `image` | 未实现 |
| `starlit` | 保留名。未实现，可被 `present` 引用，但不显示任何页面 |
| `html`、`video`、`process` | 未实现 |

## 热重载

程序每 20 秒检查配置文件修改时间。保存后约 20 秒内生效。

| 范围 | 是否热更新 |
|---|---|
| `ledger`、`policy`、`inputs`、`interaction` 数值 | 是 |
| `[[breaks]]` 的阈值、时长、门槛 | 是（进行中的休息不变） |
| `hud` 的字段、角落、透明度 | 是 |
| `transitions.blink`、`max_trough_extension` | 是 |
| `trusted_mode` | 是 |
| `data_dir`、`autostart` | 否 |
| `transitions.enabled` | 否 |
| 按键、托盘理由 | 否 |
| `theme_ready_timeout`、`on_top_all_monitors` 的窗口尺寸 | 下次建窗 |

配置有错误时，程序保留旧配置，并在控制台打印提示。

## 校验规则

以下情况是错误，程序拒绝启动或保留旧配置：

- TOML 语法错误。
- 类型错误，例如把时长写成数字。
- 未知枚举值，例如 `tier = "medium"`。
- `min_duration > duration`。
- `require_away > duration`。
- `tier` 重复。
- `reasons` 为空或重复。
- `inputs.away` 包含 `idle`、`session_locked`、`display_off` 以外的名字。`idle` 是弱证据，但允许写在这个列表里。
- `inputs.suppress` 包含非抑制原因。
- `present` 引用了未定义且非内置的主题。

未知键是警告，不是错误。`debt_over` 大于 `debt_cap` 也是警告：这种条件永远触发不了，配置仍会加载。
`config check --strict` 会把警告升级为退出码 1。
