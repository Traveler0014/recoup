//! 配置 schema：一棵静态树，键路径 → 类型 + 默认值 + 说明。
//!
//! 职责：这是"什么是合法配置"的**单一事实源**。加载器按它走一遍 TOML，
//! `config init` 按它生成带注释的默认文件，`config check` 按它打印来源。
//!
//! 关键决策与为什么：
//! - **schema 是树而不是 `serde` 派生**：serde 给得出类型错误，给不出**源码位置**
//!   与**生效值来源**，而这两样正是 S2 的交付物。树还让 `themes` 这种开放段
//!   可以声明为"自由结构"，不产生未知键噪音。
//! - 默认值用 `fn() -> Value`（而不是 `const`）：`Value` 里有 `String`，不能 const；
//!   函数指针可以放在静态表里，且零成本。
//! - 默认值全部**先铺进生效表**再叠加用户值：这样"每个键都有值 + 有来源"，
//!   类型化构建不需要 Option 到处兜，`config check` 也能完整打印。
//!
//! 契约：`ROOT` 里的路径与 `Config` 字段一一对应（validate 与 render 都按它走）。
//! 参见 docs/THEME-AND-CONFIG.md §5、docs/decisions.md「主题与配置」。

use super::Value;

/// 叶子节点的类型。`DurationMs` 与 `Duration` 的区别是**毫秒是否合法**。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Int,
    Float,
    Str,
    /// 时长字面量，毫秒非法（例如 `"30m"`、`"20s"`）
    Duration,
    /// 时长字面量，允许毫秒（过场参数）
    DurationMs,
    /// 整数分数 `"1/60"`（账本的累积/偿还比例）
    Ratio,
    /// 字符串枚举，限定取值
    Enum(&'static [&'static str]),
    /// 字符串数组
    StrList,
}

impl Kind {
    /// 诊断里"期望："一行的内容。
    pub fn expect(&self) -> String {
        match self {
            Kind::Bool => "true / false".into(),
            Kind::Int => "整数".into(),
            Kind::Float => "小数".into(),
            Kind::Str => "字符串".into(),
            Kind::Duration => "时长，如 \"30s\" / \"5m\" / \"1h30m\"".into(),
            Kind::DurationMs => "时长，如 \"800ms\" / \"1.2s\"".into(),
            Kind::Ratio => "分数，如 \"1/1\" / \"1/2\" / \"1/60\"".into(),
            Kind::Enum(vals) => format!("其中之一：{}", vals.join(" / ")),
            Kind::StrList => "字符串数组，如 [\"a\", \"b\"]".into(),
        }
    }
}

/// 树的节点。
pub enum Node {
    Leaf {
        kind: Kind,
        default: fn() -> Value,
        doc: &'static str,
    },
    Table(&'static [(&'static str, &'static Node)]),
    /// `[[breaks]]` 这种数组表。每项按内部字段表校验。
    ArrayOfTables(&'static [(&'static str, &'static Node)]),
    /// 已知键按 schema 校验、**其余键自由接受**（不报未知键）。
    /// 用于 `[transitions.*]`：核心认识的几个旋钮要严格，各过场自己的参数留给过场。
    TableOpen(&'static [(&'static str, &'static Node)]),
    /// 开放段：任意键都接受，不报未知键（`[themes.*]` / `[transitions.*]`）。
    Free(&'static str),
}

// ---------------------------------------------------------------- 默认值

fn d_true() -> Value {
    Value::Bool(true)
}
fn d_false() -> Value {
    Value::Bool(false)
}
fn d_data_dir() -> Value {
    Value::Str("~/.local/share/recoup".into())
}
fn d_theme_ready() -> Value {
    Value::Duration(800)
}
fn d_base_interval() -> Value {
    Value::Duration(30 * 60_000)
}
fn d_debt_cap() -> Value {
    Value::Duration(5 * 60_000)
}
fn d_two_min() -> Value {
    Value::Duration(2 * 60_000)
}
fn d_blink() -> Value {
    Value::Duration(180)
}
fn d_trough_ext() -> Value {
    Value::Duration(800)
}
fn d_grace() -> Value {
    Value::Duration(60_000)
}
fn d_sixtieth() -> Value {
    Value::Ratio(1, 60)
}
fn d_one() -> Value {
    Value::Ratio(1, 1)
}
fn d_half() -> Value {
    Value::Ratio(1, 2)
}
fn d_zero_i() -> Value {
    Value::Int(0)
}
fn d_two_i() -> Value {
    Value::Int(2)
}
fn d_three_i() -> Value {
    Value::Int(3)
}
fn d_pre_announce() -> Value {
    Value::Duration(20_000)
}
fn d_postpone_duration() -> Value {
    Value::Duration(5 * 60_000)
}
fn d_hold_ms() -> Value {
    Value::Duration(1_200)
}
fn d_escalate_step() -> Value {
    Value::Duration(15_000)
}
fn d_escalate_cap() -> Value {
    Value::Duration(60_000)
}
fn d_idle_threshold() -> Value {
    Value::Duration(15_000)
}
fn d_break_idle_threshold() -> Value {
    Value::Duration(8_000)
}
fn d_session_gap() -> Value {
    Value::Duration(30 * 60_000)
}
fn d_away_signals() -> Value {
    Value::StrList(vec![
        "idle".into(),
        "session_locked".into(),
        "display_off".into(),
    ])
}
fn d_suppress_reasons() -> Value {
    // 这些状态下**不弹提醒**（不是离席、不清债、不停记账，只留痕）。
    Value::StrList(vec![
        "fullscreen".into(),
        "busy_fullscreen".into(),
        "presentation".into(),
    ])
}
fn d_reasons() -> Value {
    Value::StrList(vec![
        "开会".into(),
        "deadline".into(),
        "正想到关键处".into(),
        "就是不想".into(),
    ])
}
fn d_hud_fields() -> Value {
    Value::StrList(vec!["credit".into(), "away".into(), "water".into()])
}
fn d_hud_opacity() -> Value {
    Value::Float(0.35)
}

/// `[inputs].away` 允许的强信号。这些是**永远成立、不可被否决**的证据。
pub const STRONG_SIGNALS: &[&str] = &["idle", "session_locked", "display_off"];
/// `[inputs].suppress` 允许的抑制原因（"别打扰"的语义，不是"打折"）。
pub const SUPPRESS_REASONS: &[&str] = &["fullscreen", "busy_fullscreen", "presentation"];
pub const TRANSITIONS: &[&str] = &["none", "iris", "fade"];
pub const ENFORCE: &[&str] = &["none", "hold_key", "away"];
pub const TIERS: &[&str] = &["micro", "short", "long"];
pub const CORNERS: &[&str] = &["bottom-right", "bottom-left", "top-right", "top-left"];
pub const ON_HIGH_SKIP: &[&str] = &["shorten", "hold"];
pub const THEME_KINDS: &[&str] = &["none", "dim", "image", "video", "html", "process"];
/// 内置主题名：不写 `[themes.*]` 也能被 `present` 引用。
/// `starlit` 是默认的休息页（M2 实现），先作为保留名存在——否则默认配置自己就报错。
pub const BUILTIN_THEMES: &[&str] = &["none", "dim", "image", "starlit"];

// ---------------------------------------------------------------- schema 树

static GENERAL: &[(&str, &Node)] = &[
    (
        "autostart",
        &Node::Leaf {
            kind: Kind::Bool,
            default: d_true,
            doc: "开机自启（需重启生效）",
        },
    ),
    (
        "data_dir",
        &Node::Leaf {
            kind: Kind::Str,
            default: d_data_dir,
            doc: "SQLite / 日志 / 导出所在目录（`~` 展开为家目录）",
        },
    ),
    (
        "on_top_all_monitors",
        &Node::Leaf {
            kind: Kind::Bool,
            default: d_true,
            doc: "覆盖层是否盖住所有显示器（需重启生效）",
        },
    ),
    (
        "theme_ready_timeout",
        &Node::Leaf {
            kind: Kind::DurationMs,
            default: d_theme_ready,
            doc: "主题首帧等待上限；超时核心照常计时并记 theme_timeout",
        },
    ),
];

static LEDGER: &[(&str, &Node)] = &[
    (
        "base_interval",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_base_interval,
            doc: "基础工作间隔（调度器据此决定何时该提醒）",
        },
    ),
    (
        "debt_cap",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_debt_cap,
            doc: "债的上限；应与\"一次长休息能还清的量\"对齐",
        },
    ),
    (
        "carry_over",
        &Node::Leaf {
            kind: Kind::Bool,
            default: d_false,
            doc: "债是否跨天结转（默认关：睡眠是终极休息，周一早上不该先欠着）",
        },
    ),
    (
        "accrue_per_work",
        &Node::Leaf {
            kind: Kind::Ratio,
            default: d_sixtieth,
            doc: "每工作一秒累积多少债",
        },
    ),
    (
        "repay_high",
        &Node::Leaf {
            kind: Kind::Ratio,
            default: d_one,
            doc: "强证据（真实离席）的偿还比例",
        },
    ),
    (
        "repay_medium",
        &Node::Leaf {
            kind: Kind::Ratio,
            default: d_half,
            doc: "弱证据（输入已停 idle / 被 downrank 的离席）的偿还比例",
        },
    ),
    (
        "utc_offset_min",
        &Node::Leaf {
            kind: Kind::Int,
            default: d_zero_i,
            doc: "本地时区相对 UTC 的分钟偏移，决定\"哪天算今天\"",
        },
    ),
    (
        "credit_self_initiated",
        &Node::Leaf {
            kind: Kind::Bool,
            default: d_true,
            doc: "计划外的自发离席（午休/接水）是否也还债",
        },
    ),
    (
        "self_initiated_min",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_two_min,
            doc: "自发离席的最短时长，短于此不记一笔",
        },
    ),
];

static POLICY: &[(&str, &Node)] = &[
    (
        "adapt",
        &Node::Leaf {
            kind: Kind::Bool,
            default: d_true,
            doc: "是否按跳过率自适应（只降门槛，不加惩罚）",
        },
    ),
    (
        "on_high_skip",
        &Node::Leaf {
            kind: Kind::Enum(ON_HIGH_SKIP),
            default: || Value::Str("shorten".into()),
            doc: "跳过率高时的动作",
        },
    ),
    (
        "escalate_after",
        &Node::Leaf {
            kind: Kind::Int,
            default: d_two_i,
            doc: "连续跳过多少次后才开始轻微加时",
        },
    ),
    (
        "escalate_step",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_escalate_step,
            doc: "每次加时多少",
        },
    ),
    (
        "escalate_cap",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_escalate_cap,
            doc: "加时上限",
        },
    ),
    (
        "trusted_mode",
        &Node::Leaf {
            kind: Kind::Bool,
            default: d_true,
            doc: "true = 只记账不阻拦；false = 短休息不可秒关（不变量不受影响）",
        },
    ),
    (
        "grace_after_suppression",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_grace,
            doc: "退出抑制（全屏/演示）后的免打扰时间：同一条\"别伏击\"的理由",
        },
    ),
    (
        "grace_after_session_start",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_grace,
            doc: "会话开始后的免打扰时间：人一坐下就被伏击是最容易导致卸载的失礼",
        },
    ),
];

static INPUTS: &[(&str, &Node)] = &[
    (
        "away",
        &Node::Leaf {
            kind: Kind::StrList,
            default: d_away_signals,
            doc: "强信号：命中即视为离席，不可被否决",
        },
    ),
    (
        "suppress",
        &Node::Leaf {
            kind: Kind::StrList,
            default: d_suppress_reasons,
            doc: "哪些状态下不弹提醒（全屏/演示）；抑制不是离席、不清债，但会留痕",
        },
    ),
    (
        "idle_threshold",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_idle_threshold,
            doc: "判\"离席\"的空闲阈值",
        },
    ),
    (
        "break_idle_threshold",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_break_idle_threshold,
            doc: "休息窗口内判\"输入已停\"的阈值（比离席松）",
        },
    ),
    (
        "session_gap",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_session_gap,
            doc: "无输入超过这个时长视为会话结束（unrested_s 归零）",
        },
    ),
];

static POSTPONE: &[(&str, &Node)] = &[
    (
        "key",
        &Node::Leaf {
            kind: Kind::Str,
            default: || Value::Str("F8".into()),
            doc: "推后键",
        },
    ),
    (
        "duration",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_postpone_duration,
            doc: "一次推后多久",
        },
    ),
    (
        "max_consecutive",
        &Node::Leaf {
            kind: Kind::Int,
            default: d_three_i,
            doc: "连续推后上限",
        },
    ),
];

static HOLD_DISMISS: &[(&str, &Node)] = &[
    (
        "key",
        &Node::Leaf {
            kind: Kind::Str,
            default: || Value::Str("Space".into()),
            doc: "长按结束键",
        },
    ),
    (
        "hold",
        &Node::Leaf {
            kind: Kind::DurationMs,
            default: d_hold_ms,
            doc: "长按多久才算数",
        },
    ),
];

static INTERACTION: &[(&str, &Node)] = &[
    (
        "pre_announce",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_pre_announce,
            doc: "提前多久预告",
        },
    ),
    ("postpone", &Node::Table(POSTPONE)),
    ("hold_dismiss", &Node::Table(HOLD_DISMISS)),
    (
        "emergency",
        &Node::Leaf {
            kind: Kind::Str,
            default: || Value::Str("Ctrl+Alt+Shift+X".into()),
            doc: "应急出口（任何时刻可用）",
        },
    ),
    (
        "skip_reason",
        &Node::Leaf {
            kind: Kind::Str,
            default: || Value::Str("always".into()),
            doc: "always / off / after:N —— 何时要求选理由",
        },
    ),
    (
        "reasons",
        &Node::Leaf {
            kind: Kind::StrList,
            default: d_reasons,
            doc: "理由芯片的取值（非空且唯一）",
        },
    ),
];

static HUD: &[(&str, &Node)] = &[
    (
        "enabled",
        &Node::Leaf {
            kind: Kind::Bool,
            default: d_true,
            doc: "核心兜底 HUD",
        },
    ),
    (
        "during_work",
        &Node::Leaf {
            kind: Kind::Bool,
            default: d_false,
            doc: "工作期间是否常驻显示 HUD（默认关：常驻会变成装饰，三天后就看不见了）",
        },
    ),
    (
        "fields",
        &Node::Leaf {
            kind: Kind::StrList,
            default: d_hud_fields,
            doc: "显示哪些字段；包含 credit 时实时显示已获得的休息秒数",
        },
    ),
    (
        "corner",
        &Node::Leaf {
            kind: Kind::Enum(CORNERS),
            default: || Value::Str("bottom-right".into()),
            doc: "HUD 角落",
        },
    ),
    (
        "opacity",
        &Node::Leaf {
            kind: Kind::Float,
            default: d_hud_opacity,
            doc: "HUD 不透明度（亮度预算：越低越好）",
        },
    ),
];

static BREAK_WHEN: &[(&str, &Node)] = &[
    (
        "every",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_base_interval,
            doc: "每工作多久触发一次",
        },
    ),
    (
        "work_continuous",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_base_interval,
            doc: "连续工作多久触发",
        },
    ),
    (
        "debt_over",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_debt_cap,
            doc: "债超过多少时触发",
        },
    ),
    (
        "natural_pause",
        &Node::Leaf {
            kind: Kind::Bool,
            default: d_false,
            doc: "是否要求落在自然停顿点（idle / 切窗）",
        },
    ),
];

static BREAK_HYDRATE: &[(&str, &Node)] = &[
    (
        "prompt",
        &Node::Leaf {
            kind: Kind::Bool,
            default: d_false,
            doc: "是否提示喝水",
        },
    ),
    (
        "goal",
        &Node::Leaf {
            kind: Kind::Int,
            default: || Value::Int(8),
            doc: "每日目标杯数",
        },
    ),
];

static BREAK_ITEM: &[(&str, &Node)] = &[
    (
        "tier",
        &Node::Leaf {
            kind: Kind::Enum(TIERS),
            default: || Value::Str("micro".into()),
            doc: "层级（同一份配置里必须唯一）",
        },
    ),
    ("when", &Node::Table(BREAK_WHEN)),
    (
        "duration",
        &Node::Leaf {
            kind: Kind::Duration,
            default: || Value::Duration(30_000),
            doc: "计划时长",
        },
    ),
    (
        "min_duration",
        &Node::Leaf {
            kind: Kind::Duration,
            default: || Value::Duration(25_000),
            doc: "达标门槛（≤ duration）",
        },
    ),
    (
        "enforce",
        &Node::Leaf {
            kind: Kind::Enum(ENFORCE),
            default: || Value::Str("none".into()),
            doc: "呈现与关闭成本：none / hold_key / away（不参与信用计算）",
        },
    ),
    (
        "accepts_idle",
        &Node::Leaf {
            kind: Kind::Bool,
            default: d_true,
            doc: "是否采信 idle 弱证据（long 应为 false）",
        },
    ),
    (
        "min_credit",
        &Node::Leaf {
            kind: Kind::Duration,
            default: || Value::Duration(12_000),
            doc: "清零 unrested 所需的最低信用",
        },
    ),
    (
        "require_away",
        &Node::Leaf {
            kind: Kind::Duration,
            default: d_zero_dur,
            doc: "仅 away 层：信用到这条线才算真离席（≤ duration）",
        },
    ),
    (
        "present",
        &Node::Leaf {
            kind: Kind::Str,
            default: || Value::Str("none".into()),
            doc: "休息期间用什么主题（须已定义或为内置）",
        },
    ),
    (
        "transition_in",
        &Node::Leaf {
            kind: Kind::Enum(TRANSITIONS),
            default: || Value::Str("none".into()),
            doc: "进入过场",
        },
    ),
    (
        "transition_out",
        &Node::Leaf {
            kind: Kind::Enum(TRANSITIONS),
            default: || Value::Str("none".into()),
            doc: "离开过场",
        },
    ),
    ("hydrate", &Node::Table(BREAK_HYDRATE)),
];

fn d_zero_dur() -> Value {
    Value::Duration(0)
}

/// 核心认识的过场旋钮；各过场自己的参数走自由段。
static TRANSITION_CFG: &[(&str, &Node)] = &[
    (
        "enabled",
        &Node::Leaf {
            kind: Kind::Bool,
            default: d_true,
            doc: "是否启用过场层（关掉 = 完全不建常驻层：0 内存、无眨眼）",
        },
    ),
    (
        "blink",
        &Node::Leaf {
            kind: Kind::DurationMs,
            default: d_blink,
            doc: "前置的一次真实眨眼时长（100-400ms 读起来才像眨眼）",
        },
    ),
    (
        "max_trough_extension",
        &Node::Leaf {
            kind: Kind::DurationMs,
            default: d_trough_ext,
            doc: "主题没就绪时谷底最多延长多久，超了就降级到 dim/none",
        },
    ),
];

pub static ROOT: &[(&str, &Node)] = &[
    ("general", &Node::Table(GENERAL)),
    ("ledger", &Node::Table(LEDGER)),
    ("policy", &Node::Table(POLICY)),
    ("inputs", &Node::Table(INPUTS)),
    ("interaction", &Node::Table(INTERACTION)),
    ("hud", &Node::Table(HUD)),
    ("breaks", &Node::ArrayOfTables(BREAK_ITEM)),
    // M2/M3 才真正生效：现在声明为开放段，避免给用户制造未知键噪音。
    ("themes", &Node::Free("主题定义（M2 生效）")),
    ("transitions", &Node::TableOpen(TRANSITION_CFG)),
];
