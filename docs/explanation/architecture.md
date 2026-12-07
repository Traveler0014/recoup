# core 与触发器

本文定身体模型落地时的代码边界。
储备怎么涨、怎么落，以 [身体模型](body.md) 为准。
规则和模块边界冲突时，规则以身体模型为准，文件怎么拆以本文为准。

尚未写进代码。

## 前提

现有 `crates/core` 整段重写。
不保留 `Engine`、债的 `reduce`、三层 `due`、过场状态机、周报和旧事件种类。
不把旧事件折成 `Body`。
旧库若还是原来的那些派生表，打开时直接报错。
不升级、不搬数据。换一个新文件再跑。

`Clock` 可以留下。
它只提供毫秒和测试里的假时钟，不是账本 API 的外壳。

`crates/app` 里的窗口文件先留在仓库里。
core 的公开类型换掉之后，app 不再调用旧入口。
`run` 和 `gui` 在接上新循环之前说明尚未接线并退出。
这是把旧调用摘掉，不是留一层兼容。

## 三个 crate

| crate | 依赖 | 职责 |
|---|---|---|
| `recoup-core` | 无 UI | 把样本收成离散位，`evolve`、`act`、`fold`，事件追加 |
| `recoup-triggers` | 只依赖 core | 进程内插件、只放行一句、表面和修复计时的判定 |
| `recoup-app` | core 与 triggers | 采样、把判定写成事件、画一句、休息表面、托盘 |

core 不依赖 triggers。
触发器若放在 app 里，Linux 上就测不到。
app 仍是 Windows-only，不进默认测试成员。
`default-members` 加上 `crates/triggers`。

判定和执行分开。
triggers 返回要追加的事件，以及要给界面的动作。
app 负责真正追加、真正把句子画出来。
测试用内存里的事件列表代替 app。

## 一次 tick

app 或测试按这个顺序走。
顺序本身是行为。

1. 读 `Sample`。core 把它收成 `Presence` 的五个离散位。位没变就不产生 `Presence`。
2. 到了心跳间隔就产生 `Heartbeat`。进程启动产生 `ProcessStarted`，正常退出产生 `ProcessStopped`。
3. 用已有事件 `fold` 出 `Body`。离开、断层和 `water_reset` 都在折叠里完成。
4. `session::step` 先看要不要关掉修复或表面。若有，先把这些事件写上，再 fold 一次。
5. 已注册的插件按固定顺序各调用一次 `on_tick`。这一轮它们看见同一份 `Body`。这一轮不改身体。插件可以在自己的状态里记下「锁屏了，等解锁」。
6. 裁定最多放行一条。测试里视为已经说出口，写下 `Prompted`。app 等句子真的出现再写。没说出口就不写。
7. 你接受、点掉、用托盘或命令补记，以及插件把锁屏再解锁估算成完成，都是另一次调用，不插进这次 `on_tick`。宿主把一项或多项 `Work` 交给 `act`，再追加对应事件。别的插件下一轮才看见新身体。

## core

### 模块

| 模块 | 内容 |
|---|---|
| `clock` | `Millis`、`Clock`、测试用的假时钟 |
| `sample` | `Sample`、`Presence`、`presence_from` |
| `body` | `Body`、修复开关、初值、上下限 |
| `sim` | `evolve`、`act`、`Work` |
| `event` | 下面这八种事件 |
| `fold` | 事件列表到 `Body` |
| `store` | 只追加 `events` |
| `config` | schema 树、加载、校验 |

删掉 `engine`、`ledger`、`schedule`、`overlay`、`policy`、`recover`、`replay`、`report`、`suppress`、`layout`、`theme`。
前台是不是全屏，由 app 填进 `Sample.fullscreen`。
core 不读窗口。

### 数值

对外仍说点和毫升。
内存里用整数：点用毫点，毫升用微升，时间用毫秒。
速率是每秒多少个毫单位。
同一串事件得到同一个 `Body`，测试用相等比较。

一段区间只走一条：上升、离开恢复，或修复恢复。
`evolve` 不把上升和下降相加。

### 离开累计

`away_run` 只活在折叠过程里。
它不进 `Body`，也不进事件。
连续离开把 `dt` 加进去，心跳切开的小段也算在一起。
回到在机器前时清零。

累计达到 `water_reset` 时，白水和茶写成初值。
这次离开剩下的时间里，水循环停住。
四项疲劳在整段 `dt` 上按离开速率下降，不写成初值。

代谢速率不看当前白水还剩多少。
白水为 0 时代谢停止。
`Drink` 把白水加到上限为止。
装不下的毫升不进入茶。

### 事件

| 事件 | 折叠时 |
|---|---|
| `Presence` | 先用旧的离散位演进到这一刻，再换上新的五位。新位是离开时，修复开关视为关闭 |
| `Heartbeat` | 离散位不变。只证明进程还活着 |
| `ProcessStopped` | 开关关闭。从这里到下一次 `ProcessStarted`，整段按离开演进 |
| `ProcessStarted` | 开关关闭。若距上一条还活着的证据超过 `heartbeat_gap`，中间整段按离开演进，不用断层前的 `active_input` |
| `Drank` | `act(Drink)` |
| `Voided` | `act(Void)`。茶本来是 0 则不写这条 |
| `RepairSet` | `act(Repair)`。这段已经是离开时，结果仍是关闭 |
| `Eased` | `act(Ease)`。把一项疲劳立刻降低配置给出的点数，到 0 为止 |
| `Prompted` | 身体不变。插件用它算冷却。它也算进程还活着 |

还活着的证据是 `Presence`、`Heartbeat`、`Drank`、`Voided`、`RepairSet`、`Eased`、`Prompted`。
`ProcessStopped` 是离开的起点，不是下一段「还在打字」的左端。

`Prompted` 里的插件标识是字符串。
core 不枚举插件的名字。
新增一套提醒不用改 core。
新增一种储备，或新增一种做功算法，才改 core，因为公式要能重放。
`Ease` 已经是做功的一种。新插件用它降低疲劳，不必再改 core。

脉冲不入库。
要核对某一段，用同一组输入再调用 `evolve` 或 `act`。
事件流仍是唯一事实来源。

### 库

只建一张 `events` 表：`id`、`at_ms`、`kind`、`payload_json`。
不建 `sessions`、`breaks`、`skips` 以及其余派生表。
打开时若看见这些旧表，返回错误，不读、不改。
没有 `rebuild_derived`。
身体每次从事件 fold。
一天大约一千多次心跳，这一步不做增量快照。

## triggers

### 触发器

```text
on_tick(ctx) -> Option<Request>
```

`ctx` 给出 `Body`、`Presence`、此刻、配置里的开口线、这个插件自己以往的 `Prompted`，以及它自己的状态。
不给出别的插件的内部字段。
对焦环要改口时，读 `Body.silt` 和配置里坐坨了的那条线。
水循环同时读白水和茶。姿势插件同时读坐坨了和自己记下的坐或站。

`Request` 含标识、紧迫程度、`whisper` 或 `settle`、一句文本，以及全屏时是 `hold` 还是可以开口。
紧迫程度为 0 等于没提交。
冷却没到也是 0。

内置插件按这个顺序注册：`film`、`cramp`、`posture`、`stuck`、`water`。
`posture` 管坐坨了和坐站切换。`water` 把接水、喝水、撒尿收成一套。
这套 `water` 是提醒插件。折叠里说的水循环停住，指的是代谢和出汗，不是这个插件。
配置可以关掉其中某一个。关掉的不调用。
插件是进程内注册的 trait。不加载动态库，也不加脚本。

都返回之后再裁定：

1. 表面开着时，丢掉疲劳插件的请求。水循环留下。
2. 留下的里面取得分最高的。得分是紧迫程度。
3. 平分时按水循环、姿势、后台满了、对焦环卡死、视网膜烧屏。水循环内部再分泡好的茶、白水。
4. 全屏并且该条是 `hold` 的 `settle`：这一拍不放行，不写 `Prompted`。不再全屏的下一拍再参加。

### 会话

表面是否开着、单独的烧屏从哪一刻开始修，放在内存里的 `Session`。
不写进事件。
进程断层之后 `Session` 是空的。折叠也已经把开关清掉。

`step` 在触发器之前处理关闭：

- 只有 `repair.film`、没有表面：`active_input` 为真，或开启时长达到 `film_repair_limit`，就要求 `RepairSet(false)`。
- 表面开着，还有通道没低于 `clear`：键鼠不关表面，也不关开关。
- 表面上的通道都低于各自的 `clear`，并且 `active_input` 连续达到 `dismiss_window`：关掉表面，并为这些通道写 `RepairSet(false)`。中间停手，这段连续键鼠重新计。
- 离散位进入离开：关掉表面。折叠会把开关视为关闭。宿主仍写出 `RepairSet(false)`，日志读得出来。折叠不依赖这几条也能清掉。

你接受时，`accept` 返回一项或多项 `Work`，以及会话和插件状态的更新，不直接改 `Body`。

| 接受 | `Work` | 状态 |
|---|---|---|
| 视网膜烧屏 | 打开 `repair.film` | 记下开始时刻。不开表面 |
| 对焦环卡死 | 打开 `repair.cramp` 和 `repair.film` | 打开表面，通道是这两项。烧屏跟着表面关，不用那一分钟上限 |
| 姿势被点掉 | 无 | 姿势不变 |
| 姿势点了切换 | `Ease` 坐坨了，点数来自该插件配置 | 坐与站对调。进程起来时记成坐着 |
| 后台满了 | 打开 `repair.stuck` | 打开表面，通道只有这项 |
| 水循环里坐着喝水 | `Drink { ml }`，毫升来自一口或一杯 | 无 |
| 水循环里倒茶 | `Void` | 无 |
| 接水或撒尿完成 | 该步自己的 `Drink` 或 `Void`，再按配置 `Ease` 坐坨了以及其他被点名的疲劳 | 这一步结束 |
| 托盘上的续一口、续一杯、倒茶 | 与坐着喝水、倒茶相同，不降坐坨了 | 表面该开还开着 |

接水或撒尿的完成，可以是你点的，也可以是这套插件把锁屏再解锁估算出来的。两条路径交同样的 `Work`。
点掉水循环的气泡，不产生 `Work`。

边缘亮不亮由身体派生：表面开着，且它的通道都低于 `clear`。
没有单独的事件。

## 配置

schema 仍放在 core，一份 TOML。
演进读取上限、上升、离开恢复、修复速率、代谢、出汗、白水初值、`water_reset`、`input_window`、`session_gap`、`heartbeat`、`heartbeat_gap`。
插件读取 `line`、`clear`、冷却、一口、一杯、`film_repair_limit`、`dismiss_window`、姿势切换和离座完成各自的 `Ease`、水循环是否用锁屏估算完成，以及每套是否启用。

校验用身体模型里的那几条不等式。
不满足就拒绝加载，并保留上一份好配置。
未知键是警告。

账本比例、三层休息、过场参数不再出现在这棵树上。
旧配置文件会碰到未知键。不自动改写那份文件。

## 测试

core 测 `evolve`、`act`、`fold`、离散位去重、心跳断层、`water_reset` 和配置拒绝。
这里不建触发器。

triggers 用假事件列表当库。
覆盖身体模型验收表里和开口、冷却、全屏、表面、修复关闭有关的行。
不链接 app，不画窗口。

旧的 `acceptance_m0` 和 `schedule_acceptance` 随旧模块删除。
不把它们改写成对新模型的适配。
新测试直接锁身体模型那张表。

## 落地

1. 换掉 core，删掉上面列出的旧模块和它们的测试。`run` 与 `gui` 改为说明尚未接线并退出，让整个 workspace 仍能编译。
2. 加上 `recoup-triggers` 和 `Session`。用假宿主锁住开口和开关。
3. app 把采样收成 `Sample`，执行 `step` 给出的动作：写事件、一句提示、不遮挡的休息表面、托盘上的三个补记。
4. 新的 `run` 与 `gui` 走这条循环之后，再去掉过场的调用。过场源文件可以晚一点删。新路径从第 1 步起就不调用它。

## 不做

- 把旧事件重放成身体。
- 做增量折叠快照。
- 把表面开关写进数据库。
- 做动态库或脚本插件。进程内的 `Trigger` trait 不是这条。
- 在 core 里放提示句子或窗口类型。
