# 一次休息的生命周期

本文说明一次休息从触发到结算的完整过程。涉及三个组件：

- `crates/core/src/schedule.rs`：决定该不该休息。
- `crates/core/src/engine.rs`：维护阶段、计时、证据划分。
- `crates/app/src/shell.rs`：呈现、接收页面回报、驱动阶段完成。

## 状态机

```
Idle
  │  due() 命中
  ▼
PreAnnounce ── 预告时长到 ──▶ Enter
                               │  过场结束或无需过场
                               ▼
                              Rest
                               │  计时达到计划时长，或用户长按结束
                               ▼
                              Exit
                               │  睁眼结束
                               ▼
                              Idle
```

任何时候发生跳过、应急或进程退出，都直接离开当前状态：

- 跳过：写 `BreakSkipped`，回到 `Idle`。
- 应急：写 `BreakSkipped(reason = emergency)`，回到 `Idle`。
- 推后：写 `BreakPostponed`，回到 `Idle`，等待推后时间。
- 进程退出：写 `BreakSettled`，结束会话，回到 `Idle`。

## 1. 规划：`due()`

每个 tick 调用一次纯函数：

```
due(balance, snapshot, schedule_policy) -> Option<DueDecision>
```

三层触发条件分别绑定账本字段：

| 条件 | 字段 | 含义 |
|---|---|---|
| `when.every` | `unrested_s` | 连续未获得有效休息的工作时长 |
| `when.work_continuous` | `current_streak_s` | 当前连续在工位段 |
| `when.debt_over` | `debt_s` | 未偿还的债 |

三个条件之间是 OR。`natural_pause` 是额外的 AND 闸门。

字段清零规则：

| 字段 | 什么时候清零 |
|---|---|
| `unrested_s` | 任何有效休息，或会话边界 |
| `current_streak_s` | short / long 的有效休息，或会话边界。微休息不清零 |
| `debt_s` | 只被信用削减 |

微休息不清零 `current_streak_s`，因为人没有离开工位。否则 short / long 的
`work_continuous` 永远达不到，三层会退化成一层。

优先级固定为 `long > short > micro`。同一时刻只返回一个结果。

## 2. 闸门

在检查触发条件之前，依次检查：

| 闸门 | 默认 | 作用 |
|---|---|---|
| 已在休息 | — | 不叠加 |
| 抑制态 | 全屏、演示、暂停 | 不打扰 |
| 退出抑制后的 grace | 60 秒 | 刚看完长视频不立刻要求离席 |
| 人在不在 | idle ≥ 15 秒 | 不对空房间弹提醒 |
| 会话开始后的 grace | 60 秒 | 刚坐下不伏击 |
| 结算后的冷却 | 5 分钟 | 不连续要求两次 |
| 推后未到点 | 5 分钟 | 尊重推后 |
| 推后超限 | 3 次 | 忽略推后，强制面对 |

自然停顿的判定在引擎里：距上次键鼠至少 1 秒，并且还没到 `idle_threshold`。
短于 1 秒不算停顿。长到会被当成「人不在」的空闲也不会开这个闸。

冷却固定 5 分钟，没有配置键。
引擎用自己记下的结算时刻，不用可能还没刷新的余额。

## 3. 进入

命中后：

1. 写 `BreakScheduled`。
2. 阶段设为 `PreAnnounce`。默认 20 秒，显示预告条。
3. 预告结束，阶段设为 `Enter`。
4. 如果该层的 `transition_in = "iris"` 且过场层可用：
   - 页面执行收拢动画，默认 180 毫秒。
   - 首个暗帧出现时页面写 `#dark:<token>:<epoch>`。
   - 宿主收到后延长看门狗，等收拢时长结束再把阶段推进到 `Rest`。
5. 如果 `transition_in = "none"`、过场层不可用、或处于 `trusted_mode`：
   - 不播放过场。
   - 宿主立即把阶段推进到 `Rest`。

`trusted_mode = true` 时不遮挡屏幕，但仍然记录休息。

## 4. 计时

只有 `Rest` 阶段累加 `rest_ms`。

每 tick 读取三个事实：

| 事实 | 判定 |
|---|---|
| 锁屏 | `session_locked` |
| 显示器关闭或变暗 | `display_off` |
| 输入停止时长 | `idle_s` |

证据划分：

| 条件 | 计入 | 置信度 |
|---|---|---|
| 锁屏或显示器关闭 | `away_ms` | high |
| 未锁屏，idle ≥ `break_idle_threshold`（默认 8 秒） | `idle_ms` | medium |
| 以上都不满足 | 无证据 | — |

遮挡层（`enforce = hold_key` 或 `away`）在「无证据」时**暂停计时**，HUD 显示
「在键鼠前，不计入」。`enforce = none`（微休息）继续走完计划时长——它本来就只是压暗
屏幕、不阻拦，停在那儿不走反而挡住视线。

暂停的同时累计「人在键鼠前」的时长：耗满一整个 `duration` 仍没有任何证据时，
按 `partial` 收工（信用 0）。不这么做，一块拿不到证据的遮罩会永远挂着，
把会话边界和离席证据一起挡在外面。

过场阶段（`Enter`、`Exit`）不计入休息时长。

## 5. 结束

正常结束条件：`rest_ms >= planned_ms`。

用户提前结束：

- 长按 `hold_dismiss.key`（默认空格）达到 `hold_dismiss.hold`（默认 1.2 秒）。
- 如果 `rest_ms < min_duration`：记为跳过，理由 `hold_end`。
- 如果 `rest_ms >= min_duration`：进入 `Exit`，按正常结算。

进入 `Exit` 后：

1. 写 `BreakRestEnded`。
2. 页面执行睁眼动画，默认 900 毫秒。
3. 页面写 `#done:<token>`。
4. 宿主收到后写 `BreakSettled`，阶段回到 `Idle`。

如果页面没有回报，看门狗在超时后强制隐藏过场层，并继续结算。
结算不会因为主题失败而丢失。

## 6. 结算

`BreakSettled` 记录的是事实：

| 字段 | 含义 |
|---|---|
| `actual_s` | `rest_ms` |
| `away_s` | 强证据秒数 |
| `idle_s` | 弱证据秒数 |
| `outcome` | `done`、`partial`、`skipped` |
| `confidence` | 有 away 时 high，否则 medium |

信用由账本按当前策略计算：

```
credit = min(
  away_s × repay(confidence) + (accepts_idle ? idle_s × repay_medium : 0),
  actual_s × repay_high
)
debt = max(0, debt - credit)
```

清零 `unrested_s` 的条件：

- `credited_s >= min_credit`
- `away_s >= require_away`

跳过与零信用完成都不清零。

## 7. 页面与宿主的契约

过场页面 `crates/app/web/iris.html` 提供：

| 方法或 hash | 作用 |
|---|---|
| `window.iris.blink(close, trough, open, token)` | 开始收拢，谷底，睁眼 |
| `window.iris.hold()` | 停在谷底，直到调用 `open()` |
| `window.iris.open()` | 开始睁眼 |
| `window.iris.reset()` | 清空画布，取消当前动画 |
| `#dark:<token>:<epoch>` | 首个暗帧已绘制 |
| `#done:<token>` | 睁眼动画结束 |
| `#ready` | 页面首帧已绘制 |

宿主侧的硬约束：

- 收到 `dark` 后必须延长看门狗 deadline，覆盖整个谷底。否则看门狗会在约 1 秒后误杀自己的画面。
- `Enter` 阶段必须在「看到 dark」「无需过场」「超时」三者之一发生时调用 `notify_enter_done`。
- `Exit` 阶段必须在「看到 done」「无需过场」「看门狗已兜底」三者之一发生时调用 `notify_exit_done`。
- 所有退出路径最终都要回到 `Idle`，并且恰好执行一次睁眼。

`OverlayMachine` 负责保证「不把屏幕留在黑屏上」。阶段推进由引擎负责。两者不能互相替代。

## 8. 无窗口模式

`recoup run` 没有页面，也没有过场。每 tick 检查：

- 阶段是 `Enter`：立即调用 `notify_enter_done`。
- 阶段是 `Exit`：立即调用 `notify_exit_done`。

这样引擎不会停在过渡阶段。

## 9. 退出

托盘「退出」触发 `RunEvent`。宿主调用 `Engine::shutdown`：

- 进行中的休息写 `BreakRestEnded` 和 `BreakSettled`。
- 活跃会话写 `WorkEnded` 和 `SessionClosed`。

`Ctrl+C` 和任务管理器结束不会执行这段逻辑。

## 10. 不变量

无论哪条路径，以下条件必须成立：

1. 债只被 `credited_s > 0` 的结算减少。
2. 跳过、零信用完成、关闭界面都不减少债。
3. 只有强证据或有效休息能清零 `unrested_s`。
4. 事件按 `at_ms` 非递减顺序追加。
5. 任何情况下都不允许屏幕停留在黑屏。看门狗与页面无关。
