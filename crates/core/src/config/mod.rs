//! 配置：纯文件、严格 schema、来源可追、错误可定位。
//!
//! 职责：把 `config.toml` 变成类型化的 `Config`，同时产出
//! ①每个键的**生效值与来源** ②带 `文件:行:列` 的**诊断**。
//!
//! 关键决策与为什么：
//! - **不把 serde 反序列化当唯一入口**：serde 给得出"类型错了"，给不出**源码位置**
//!   与**生效值来源**，而这两样正是这个模块的交付物。这里用 `toml_edit` 保住 span，
//!   按 `schema.rs` 的静态树走一遍，产出 `(值, 来源, 位置) 三元组`。
//! - **默认值先全部铺进生效表再叠用户值**：任何时刻"每个键都有值 + 有来源"，
//!   `config check` 能完整打印，类型化构建也不用 Option 到处兜。
//! - **加载永不失败**：TOML 语法错、类型错都只产生诊断 + 退回内置默认。
//!   运行期"保留上一份好配置"是 app 层的决定（这里只负责说清楚错在哪）。
//! - **未知键是 warning 不是 error**（`config check --strict` 才升级）：运行期严格
//!   会让人不敢改配置；但类型错误必须致命，否则会出现"静默用了别的值"。
//!
//! 契约：`load_str`/`load_file` 总是返回 `Loaded`；`Loaded::diagnostics` 里的
//! 每条都能渲染成 `<file>:<line>:<col> <键路径>: <消息>` + 一行"期望："。
//! 参见 docs/reference/config.md、docs/explanation/decisions.md「主题与配置」。

pub mod duration;
pub mod render;
pub mod schema;
pub mod validate;

use std::collections::BTreeMap;
use std::path::Path;

use crate::event::{Enforce, Tier};
use crate::ledger::{LedgerPolicy, Ratio, TierPolicy, Tiers};

pub use duration::{format_duration, parse_duration, DurationError};
pub use render::{default_config_toml, dump_effective};
pub use schema::{Kind, Node};

// ---------------------------------------------------------------- 值 / 来源 / 诊断

/// 配置里一个键的取值（已解析、已类型化）。
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    StrList(Vec<String>),
    /// 毫秒
    Duration(i64),
    /// 整数分数
    Ratio(i64, i64),
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Str(_) => "string",
            Value::StrList(_) => "string[]",
            Value::Duration(_) => "duration",
            Value::Ratio(_, _) => "ratio",
        }
    }

    /// 渲染成可回读的 TOML 右侧（`--dump-effective` / `config init` 用）。
    pub fn to_toml(&self) -> String {
        match self {
            Value::Bool(v) => v.to_string(),
            Value::Int(v) => v.to_string(),
            Value::Float(v) => {
                if v.fract() == 0.0 {
                    format!("{v:.1}")
                } else {
                    v.to_string()
                }
            }
            Value::Str(v) => format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")),
            Value::StrList(v) => format!(
                "[{}]",
                v.iter()
                    .map(|s| format!("\"{}\"", s.replace('"', "\\\"")))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Value::Duration(ms) => format!("\"{}\"", format_duration(*ms)),
            Value::Ratio(n, d) => format!("\"{n}/{d}\""),
        }
    }
}

/// 一个生效值从哪来。`config check` 就靠它回答"我改的这行到底生效了吗"。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Builtin,
    User(String),
    Theme(String),
    Cli,
}

impl Source {
    pub fn label(&self) -> String {
        match self {
            Source::Builtin => "内置默认".into(),
            Source::User(f) => format!("用户配置 {f}"),
            Source::Theme(t) => format!("主题 {t}"),
            Source::Cli => "命令行".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Effective {
    pub value: Value,
    pub source: Source,
    /// 源码位置（行、列，1 基）。内置默认没有位置。
    pub line: Option<usize>,
    pub col: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Warning,
    Error,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub severity: Severity,
    pub file: Option<String>,
    pub line: Option<usize>,
    pub col: Option<usize>,
    pub path: String,
    pub message: String,
    /// 第二行："期望/合法值"。
    pub help: String,
}

impl Diagnostic {
    pub fn render(&self) -> String {
        let loc = match (&self.file, self.line, self.col) {
            (Some(f), Some(l), Some(c)) => format!("{f}:{l}:{c}"),
            (Some(f), _, _) => f.clone(),
            _ => "<内置默认>".to_string(),
        };
        format!(
            "{} {}: {}\n  期望: {}",
            loc, self.path, self.message, self.help
        )
    }
}

/// 一次加载的全部产物。
#[derive(Clone, Debug)]
pub struct Loaded {
    pub config: Config,
    pub effective: BTreeMap<String, Effective>,
    pub diagnostics: Vec<Diagnostic>,
    /// 配置来自哪里（文件路径，或 `<defaults>`）。
    pub origin: String,
}

impl Loaded {
    pub fn errors(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count()
    }

    pub fn warnings(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .count()
    }

    pub fn has_errors(&self) -> bool {
        self.errors() > 0
    }

    /// 退出码：0 正常 / 1 `--strict` 下有 warning / 2 有 error。
    pub fn exit_code(&self, strict: bool) -> i32 {
        if self.has_errors() {
            2
        } else if strict && self.warnings() > 0 {
            1
        } else {
            0
        }
    }

    pub fn render_diagnostics(&self) -> String {
        self.diagnostics
            .iter()
            .map(Diagnostic::render)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

// ---------------------------------------------------------------- 类型化配置

#[derive(Clone, Debug, PartialEq)]
pub struct General {
    pub autostart: bool,
    pub data_dir: String,
    pub on_top_all_monitors: bool,
    pub theme_ready_timeout_ms: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Transitions {
    /// 关掉就完全不建常驻过场层（省钱、也没有眨眼）。
    pub enabled: bool,
    pub blink_ms: i64,
    pub max_trough_extension_ms: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Policy {
    pub adapt: bool,
    pub grace_after_session_start_ms: i64,
    pub grace_after_suppression_ms: i64,
    pub on_high_skip: String,
    pub escalate_after: i64,
    pub escalate_step_ms: i64,
    pub escalate_cap_ms: i64,
    pub trusted_mode: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WhenCfg {
    pub every_ms: Option<i64>,
    pub work_continuous_ms: Option<i64>,
    pub debt_over_ms: Option<i64>,
    pub natural_pause: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BreakCfg {
    pub tier: Tier,
    pub when: WhenCfg,
    pub duration_ms: i64,
    pub min_ms: i64,
    pub enforce: Enforce,
    pub accepts_idle: bool,
    pub min_credit_ms: i64,
    pub require_away_ms: i64,
    pub present: String,
    pub transition_in: String,
    pub transition_out: String,
    pub hydrate: Option<(bool, i64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Inputs {
    pub away: Vec<String>,
    /// 哪些状态下不弹提醒（抑制）。
    pub suppress: Vec<String>,
    pub idle_threshold_ms: i64,
    pub break_idle_threshold_ms: i64,
    /// 无输入超过这个时长视为"会话结束"（unrested_s 归零）。
    pub session_gap_ms: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Interaction {
    pub pre_announce_ms: i64,
    pub postpone_key: String,
    pub postpone_duration_ms: i64,
    pub postpone_max: i64,
    pub hold_key: String,
    pub hold_ms: i64,
    pub emergency: String,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hud {
    pub enabled: bool,
    /// 工作期间是否常驻显示（默认 false：只在本层需要时才出现）。
    pub during_work: bool,
    pub fields: Vec<String>,
    pub corner: String,
    pub opacity: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThemeCfg {
    pub kind: String,
    pub params: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub general: General,
    pub transitions: Transitions,
    pub ledger: LedgerPolicy,
    pub policy: Policy,
    pub breaks: Vec<BreakCfg>,
    pub inputs: Inputs,
    pub interaction: Interaction,
    pub hud: Hud,
    pub themes: BTreeMap<String, ThemeCfg>,
}

impl Default for Config {
    /// 完全由 schema 的内置默认构建（`--config` 指向的文件不存在时也是这份）。
    fn default() -> Self {
        let mut eff = BTreeMap::new();
        seed_defaults(schema::ROOT, "", &mut eff);
        build_config(&eff)
    }
}

/// 内置默认的三层休息。用户没写 `[[breaks]]` 时用它。
pub fn default_breaks() -> Vec<BreakCfg> {
    vec![
        BreakCfg {
            tier: Tier::Micro,
            when: WhenCfg {
                every_ms: Some(30 * 60_000),
                work_continuous_ms: None,
                debt_over_ms: None,
                natural_pause: false,
            },
            duration_ms: 30_000,
            min_ms: 25_000,
            enforce: Enforce::None,
            accepts_idle: true,
            min_credit_ms: 12_000,
            require_away_ms: 0,
            present: "dim".into(),
            transition_in: "none".into(),
            transition_out: "none".into(),
            hydrate: None,
        },
        BreakCfg {
            tier: Tier::Short,
            when: WhenCfg {
                every_ms: None,
                work_continuous_ms: Some(50 * 60_000),
                debt_over_ms: None,
                natural_pause: false,
            },
            duration_ms: 90_000,
            min_ms: 40_000,
            enforce: Enforce::HoldKey,
            accepts_idle: true,
            min_credit_ms: 20_000,
            require_away_ms: 0,
            // 内置 `dim` 而不是保留名 `starlit`：后者要到 M2 才有页面，
            // 现在引用它等于"休息期间什么都不显示"（遮罩不出现、也没有页面）。
            present: "dim".into(),
            transition_in: "iris".into(),
            transition_out: "iris".into(),
            hydrate: None,
        },
        BreakCfg {
            tier: Tier::Long,
            when: WhenCfg {
                // 注意：debt_over 必须 ≤ debt_cap（默认 5m），否则永远触发不了；
                // 长层的自然触发条件是"连续未有效休息 2 小时"。
                every_ms: None,
                work_continuous_ms: Some(120 * 60_000),
                debt_over_ms: None,
                natural_pause: true,
            },
            duration_ms: 5 * 60_000,
            min_ms: 60_000,
            enforce: Enforce::Away,
            accepts_idle: false,
            min_credit_ms: 240_000,
            require_away_ms: 240_000,
            present: "dim".into(),
            transition_in: "iris".into(),
            transition_out: "iris".into(),
            hydrate: Some((true, 8)),
        },
    ]
}

/// 从生效表构建类型化配置。因为默认值已全部铺好，这里是全函数。
pub fn build_config(eff: &BTreeMap<String, Effective>) -> Config {
    let breaks = build_breaks(eff);
    Config {
        general: General {
            autostart: get_bool(eff, "general.autostart"),
            data_dir: get_str(eff, "general.data_dir"),
            on_top_all_monitors: get_bool(eff, "general.on_top_all_monitors"),
            theme_ready_timeout_ms: get_dur(eff, "general.theme_ready_timeout"),
        },
        transitions: Transitions {
            enabled: get_bool(eff, "transitions.enabled"),
            blink_ms: get_dur(eff, "transitions.blink"),
            max_trough_extension_ms: get_dur(eff, "transitions.max_trough_extension"),
        },
        ledger: LedgerPolicy {
            base_interval_s: get_dur(eff, "ledger.base_interval") / 1000,
            debt_cap_s: get_dur(eff, "ledger.debt_cap") / 1000,
            accrue_per_work_s: get_ratio(eff, "ledger.accrue_per_work"),
            repay_high: get_ratio(eff, "ledger.repay_high"),
            repay_medium: get_ratio(eff, "ledger.repay_medium"),
            carry_over: get_bool(eff, "ledger.carry_over"),
            utc_offset_min: get_int(eff, "ledger.utc_offset_min") as i32,
            credit_self_initiated: get_bool(eff, "ledger.credit_self_initiated"),
            self_initiated_min_s: get_dur(eff, "ledger.self_initiated_min") / 1000,
            // 不是配置项：这是账本的防御性上限（单个工作区间 ≤ 4 小时），
            // 理由见 `LedgerPolicy::max_work_span_s`。
            max_work_span_s: LedgerPolicy::default().max_work_span_s,
            tiers: tiers_from(&breaks),
        },
        policy: Policy {
            adapt: get_bool(eff, "policy.adapt"),
            grace_after_session_start_ms: get_dur(eff, "policy.grace_after_session_start"),
            grace_after_suppression_ms: get_dur(eff, "policy.grace_after_suppression"),
            on_high_skip: get_str(eff, "policy.on_high_skip"),
            escalate_after: get_int(eff, "policy.escalate_after"),
            escalate_step_ms: get_dur(eff, "policy.escalate_step"),
            escalate_cap_ms: get_dur(eff, "policy.escalate_cap"),
            trusted_mode: get_bool(eff, "policy.trusted_mode"),
        },
        breaks,
        inputs: Inputs {
            away: get_list(eff, "inputs.away"),
            suppress: get_list(eff, "inputs.suppress"),
            idle_threshold_ms: get_dur(eff, "inputs.idle_threshold"),
            break_idle_threshold_ms: get_dur(eff, "inputs.break_idle_threshold"),
            session_gap_ms: get_dur(eff, "inputs.session_gap"),
        },
        interaction: Interaction {
            pre_announce_ms: get_dur(eff, "interaction.pre_announce"),
            postpone_key: get_str(eff, "interaction.postpone.key"),
            postpone_duration_ms: get_dur(eff, "interaction.postpone.duration"),
            postpone_max: get_int(eff, "interaction.postpone.max_consecutive"),
            hold_key: get_str(eff, "interaction.hold_dismiss.key"),
            hold_ms: get_dur(eff, "interaction.hold_dismiss.hold"),
            emergency: get_str(eff, "interaction.emergency"),
            reasons: get_list(eff, "interaction.reasons"),
        },
        hud: Hud {
            enabled: get_bool(eff, "hud.enabled"),
            during_work: get_bool(eff, "hud.during_work"),
            fields: get_list(eff, "hud.fields"),
            corner: get_str(eff, "hud.corner"),
            opacity: get_float(eff, "hud.opacity"),
        },
        themes: build_themes(eff),
    }
}

fn build_breaks(eff: &BTreeMap<String, Effective>) -> Vec<BreakCfg> {
    // 生效表里带方括号后缀的键就是 [[breaks]] 的项，例如 breaks[0].duration
    let mut idx: Vec<usize> = eff
        .keys()
        .filter_map(|k| {
            k.strip_prefix("breaks[")?
                .split(']')
                .next()?
                .parse::<usize>()
                .ok()
        })
        .collect();
    idx.sort_unstable();
    idx.dedup();
    if idx.is_empty() {
        return default_breaks();
    }
    let defaults = default_breaks();
    idx.into_iter()
        .map(|i| {
            let p = |k: &str| format!("breaks[{i}].{k}");
            let tier = parse_tier(&get_str(eff, &p("tier")));
            let base = defaults
                .iter()
                .find(|b| b.tier == tier)
                .cloned()
                .unwrap_or_else(|| defaults[0].clone());
            let enforce = parse_enforce(&get_str_or(eff, &p("enforce"), "none"));
            // accepts_idle 的默认值必须跟层走：away 层默认不采信弱证据。
            let accepts_idle_default = match enforce {
                Enforce::Away => false,
                _ => base.accepts_idle,
            };
            BreakCfg {
                tier,
                when: WhenCfg {
                    every_ms: opt_dur(eff, &p("when.every")),
                    work_continuous_ms: opt_dur(eff, &p("when.work_continuous")),
                    debt_over_ms: opt_dur(eff, &p("when.debt_over")),
                    natural_pause: get_bool_or(eff, &p("when.natural_pause"), false),
                },
                duration_ms: get_dur_or(eff, &p("duration"), base.duration_ms),
                min_ms: get_dur_or(eff, &p("min_duration"), base.min_ms),
                enforce,
                accepts_idle: get_bool_or(eff, &p("accepts_idle"), accepts_idle_default),
                min_credit_ms: get_dur_or(eff, &p("min_credit"), base.min_credit_ms),
                require_away_ms: get_dur_or(eff, &p("require_away"), 0),
                present: get_str_or(eff, &p("present"), "none"),
                transition_in: get_str_or(eff, &p("transition_in"), "none"),
                transition_out: get_str_or(eff, &p("transition_out"), "none"),
                hydrate: if eff.contains_key(&p("hydrate.prompt")) {
                    Some((
                        get_bool_or(eff, &p("hydrate.prompt"), false),
                        get_int_or(eff, &p("hydrate.goal"), 8),
                    ))
                } else {
                    None
                },
            }
        })
        .collect()
}

fn tiers_from(breaks: &[BreakCfg]) -> Tiers {
    let d = LedgerPolicy::default().tiers;
    let pick = |t: Tier, fallback: TierPolicy| -> TierPolicy {
        match breaks.iter().find(|b| b.tier == t) {
            Some(b) => TierPolicy {
                enforce: b.enforce,
                planned_s: b.duration_ms / 1000,
                min_s: b.min_ms / 1000,
                require_away_s: b.require_away_ms / 1000,
                accepts_idle: b.accepts_idle,
                min_credit_s: b.min_credit_ms / 1000,
            },
            None => fallback,
        }
    };
    Tiers {
        micro: pick(Tier::Micro, d.micro),
        short: pick(Tier::Short, d.short),
        long: pick(Tier::Long, d.long),
    }
}

fn build_themes(eff: &BTreeMap<String, Effective>) -> BTreeMap<String, ThemeCfg> {
    let mut out: BTreeMap<String, ThemeCfg> = BTreeMap::new();
    for (path, e) in eff {
        let Some(rest) = path.strip_prefix("themes.") else {
            continue;
        };
        let mut parts = rest.splitn(2, '.');
        let Some(name) = parts.next() else { continue };
        let leaf = parts.next();
        let entry = out.entry(name.to_string()).or_insert_with(|| ThemeCfg {
            kind: "none".into(),
            params: BTreeMap::new(),
        });
        match leaf {
            Some("kind") => entry.kind = value_as_string(&e.value).unwrap_or_default(),
            Some(other) => {
                // `params = { exposure = 1.0 }` 会被展开成 `params.exposure`
                let key = other.strip_prefix("params.").unwrap_or(other);
                entry.params.insert(key.to_string(), e.value.clone());
            }
            None => {}
        }
    }
    out
}

fn value_as_string(v: &Value) -> Option<String> {
    match v {
        Value::Str(s) => Some(s.clone()),
        _ => None,
    }
}

pub fn parse_tier(s: &str) -> Tier {
    match s {
        "short" => Tier::Short,
        "long" => Tier::Long,
        _ => Tier::Micro,
    }
}

pub fn parse_enforce(s: &str) -> Enforce {
    match s {
        "hold_key" => Enforce::HoldKey,
        "away" => Enforce::Away,
        _ => Enforce::None,
    }
}

// ---------------------------------------------------------------- 取值助手
// 全部走"生效表里一定有"这条不变量，因此不需要 Option。

fn get_bool(eff: &BTreeMap<String, Effective>, p: &str) -> bool {
    matches!(eff.get(p).map(|e| &e.value), Some(Value::Bool(true)))
}
fn get_int(eff: &BTreeMap<String, Effective>, p: &str) -> i64 {
    match eff.get(p).map(|e| &e.value) {
        Some(Value::Int(v)) => *v,
        _ => 0,
    }
}
fn get_float(eff: &BTreeMap<String, Effective>, p: &str) -> f64 {
    match eff.get(p).map(|e| &e.value) {
        Some(Value::Float(v)) => *v,
        Some(Value::Int(v)) => *v as f64,
        _ => 0.0,
    }
}
fn get_str(eff: &BTreeMap<String, Effective>, p: &str) -> String {
    get_str_or(eff, p, "")
}
fn get_str_or(eff: &BTreeMap<String, Effective>, p: &str, dflt: &str) -> String {
    match eff.get(p).map(|e| &e.value) {
        Some(Value::Str(s)) => s.clone(),
        _ => dflt.to_string(),
    }
}
fn get_bool_or(eff: &BTreeMap<String, Effective>, p: &str, dflt: bool) -> bool {
    match eff.get(p).map(|e| &e.value) {
        Some(Value::Bool(v)) => *v,
        _ => dflt,
    }
}
fn get_int_or(eff: &BTreeMap<String, Effective>, p: &str, dflt: i64) -> i64 {
    match eff.get(p).map(|e| &e.value) {
        Some(Value::Int(v)) => *v,
        _ => dflt,
    }
}
fn get_dur(eff: &BTreeMap<String, Effective>, p: &str) -> i64 {
    get_dur_or(eff, p, 0)
}
fn get_dur_or(eff: &BTreeMap<String, Effective>, p: &str, dflt: i64) -> i64 {
    match eff.get(p).map(|e| &e.value) {
        Some(Value::Duration(v)) => *v,
        _ => dflt,
    }
}
/// `None` 表示"用户没写这个键"（用于 `when` 的四种触发条件是互斥的语义）。
fn opt_dur(eff: &BTreeMap<String, Effective>, p: &str) -> Option<i64> {
    match eff.get(p).map(|e| &e.value) {
        Some(Value::Duration(v)) => Some(*v),
        _ => None,
    }
}
fn get_list(eff: &BTreeMap<String, Effective>, p: &str) -> Vec<String> {
    match eff.get(p).map(|e| &e.value) {
        Some(Value::StrList(v)) => v.clone(),
        _ => Vec::new(),
    }
}
fn get_ratio(eff: &BTreeMap<String, Effective>, p: &str) -> Ratio {
    match eff.get(p).map(|e| &e.value) {
        Some(Value::Ratio(n, d)) => Ratio::new(*n, *d),
        _ => Ratio::ONE,
    }
}

// ---------------------------------------------------------------- 加载

/// 从字符串加载（测试与 `--config -` 用）。`origin` 会出现在诊断里。
pub fn load_str(origin: &str, text: &str) -> Loaded {
    let mut eff = BTreeMap::new();
    let mut diags = Vec::new();
    seed_defaults(schema::ROOT, "", &mut eff);

    let doc: toml_edit::ImDocument<String> = match text.parse() {
        Ok(d) => d,
        Err(e) => {
            let (line, col) = e.span().map(|r| line_col(text, r.start)).unwrap_or((1, 1));
            diags.push(Diagnostic {
                severity: Severity::Error,
                file: Some(origin.to_string()),
                line: Some(line),
                col: Some(col),
                path: "<文件>".into(),
                message: format!("TOML 语法错误：{}", first_line(&e.to_string())),
                help: "先修语法；其余键会退回内置默认".into(),
            });
            return Loaded {
                config: build_config(&eff),
                effective: eff,
                diagnostics: diags,
                origin: origin.to_string(),
            };
        }
    };

    walk(
        schema::ROOT,
        doc.as_table(),
        "",
        origin,
        text,
        &mut eff,
        &mut diags,
        true,
    );
    validate::check(&build_config(&eff), &eff, origin, &mut diags);
    Loaded {
        config: build_config(&eff),
        effective: eff,
        diagnostics: diags,
        origin: origin.to_string(),
    }
}

/// 从文件加载。文件不存在 → 内置默认 + 一条 warning（告诉用户该放哪）。
pub fn load_file(path: &Path) -> Loaded {
    let origin = path.display().to_string();
    match std::fs::read_to_string(path) {
        Ok(text) => load_str(&origin, &text),
        Err(_) => {
            let mut eff = BTreeMap::new();
            seed_defaults(schema::ROOT, "", &mut eff);
            let mut diags = vec![Diagnostic {
                severity: Severity::Warning,
                file: Some(origin.clone()),
                line: None,
                col: None,
                path: "<文件>".into(),
                message: "配置文件不存在，正在使用内置默认".into(),
                help: format!("运行 `recoup config init` 生成一份带注释的默认配置到 {origin}"),
            }];
            validate::check(&build_config(&eff), &eff, &origin, &mut diags);
            Loaded {
                config: build_config(&eff),
                effective: eff,
                diagnostics: diags,
                origin,
            }
        }
    }
}

/// 命令行覆盖：优先级最高。
pub fn apply_cli(loaded: &mut Loaded, overrides: &[(String, Value)]) {
    for (path, value) in overrides {
        loaded.effective.insert(
            path.clone(),
            Effective {
                value: value.clone(),
                source: Source::Cli,
                line: None,
                col: None,
            },
        );
    }
    loaded.config = build_config(&loaded.effective);
}

/// 把 schema 的全部默认值铺进生效表（来源 = 内置）。
fn seed_defaults(
    fields: &'static [(&'static str, &'static Node)],
    prefix: &str,
    eff: &mut BTreeMap<String, Effective>,
) {
    for (name, node) in fields {
        let path = join(prefix, name);
        match node {
            Node::Leaf { default, .. } => {
                eff.insert(
                    path,
                    Effective {
                        value: default(),
                        source: Source::Builtin,
                        line: None,
                        col: None,
                    },
                );
            }
            Node::Table(sub) | Node::TableOpen(sub) => seed_defaults(sub, &path, eff),
            Node::ArrayOfTables(_) | Node::Free(_) => {}
        }
    }
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}.{name}")
    }
}

#[allow(clippy::too_many_arguments)]
fn walk(
    fields: &'static [(&'static str, &'static Node)],
    table: &dyn toml_edit::TableLike,
    prefix: &str,
    origin: &str,
    text: &str,
    eff: &mut BTreeMap<String, Effective>,
    diags: &mut Vec<Diagnostic>,
    strict_unknown: bool,
) {
    for (key, item) in table.iter() {
        let Some((_, node)) = fields.iter().find(|(k, _)| *k == key) else {
            if strict_unknown {
                let (line, col) = span_of_item(item, text);
                diags.push(Diagnostic {
                    severity: Severity::Warning,
                    file: Some(origin.to_string()),
                    line: Some(line),
                    col: Some(col),
                    path: join(prefix, key),
                    message: "未知配置键（已忽略）".into(),
                    help: "检查拼写；`recoup config check --strict` 会把它升级为错误".into(),
                });
            } else {
                // 开放表：不认识的键照收（可能有别的读者在用）
                walk_free(item, &join(prefix, key), origin, text, eff);
            }
            continue;
        };
        let path = join(prefix, key);
        match node {
            Node::Leaf { kind, .. } => {
                let (line, col) = span_of_item(item, text);
                match convert(item, *kind) {
                    Ok(value) => {
                        eff.insert(
                            path,
                            Effective {
                                value,
                                source: Source::User(origin.to_string()),
                                line: Some(line),
                                col: Some(col),
                            },
                        );
                    }
                    Err(help) => diags.push(Diagnostic {
                        severity: Severity::Error,
                        file: Some(origin.to_string()),
                        line: Some(line),
                        col: Some(col),
                        path,
                        message: format!("类型不对：当前是 {}", describe(item)),
                        help,
                    }),
                }
            }
            Node::Table(sub) => match as_table_like(item) {
                Some(t) => walk(sub, t, &path, origin, text, eff, diags, true),
                None => {
                    let (line, col) = span_of_item(item, text);
                    diags.push(Diagnostic {
                        severity: Severity::Error,
                        file: Some(origin.to_string()),
                        line: Some(line),
                        col: Some(col),
                        path,
                        message: format!("这里应该是一个表（[{}]）", join(prefix, key)),
                        help: "写成 TOML 表，例如 [general] / [ledger]".into(),
                    });
                }
            },
            Node::ArrayOfTables(sub) => match item.as_array_of_tables() {
                Some(aot) => {
                    for (i, t) in aot.iter().enumerate() {
                        walk(
                            sub,
                            t,
                            &format!("{path}[{i}]"),
                            origin,
                            text,
                            eff,
                            diags,
                            true,
                        );
                    }
                }
                None => {
                    let (line, col) = span_of_item(item, text);
                    diags.push(Diagnostic {
                        severity: Severity::Error,
                        file: Some(origin.to_string()),
                        line: Some(line),
                        col: Some(col),
                        path,
                        message: "这里应该是 [[...]] 数组表".into(),
                        help: format!("写成 [[{}]] 形式", join(prefix, key)),
                    });
                }
            },
            Node::TableOpen(sub) => match as_table_like(item) {
                // 已知键严格、其余键自由：不过度约束属于别人的参数
                Some(t) => walk(sub, t, &path, origin, text, eff, diags, false),
                None => {
                    let (line, col) = span_of_item(item, text);
                    diags.push(Diagnostic {
                        severity: Severity::Error,
                        file: Some(origin.to_string()),
                        line: Some(line),
                        col: Some(col),
                        path,
                        message: "这里应该是一个表".into(),
                        help: "写成 TOML 表".into(),
                    });
                }
            },
            Node::Free(_) => walk_free(item, &path, origin, text, eff),
        }
    }
}

/// 开放段：任意键都收，不报未知键（`[themes.*]` / `[transitions.*]`）。
fn walk_free(
    item: &toml_edit::Item,
    prefix: &str,
    origin: &str,
    text: &str,
    eff: &mut BTreeMap<String, Effective>,
) {
    if let Some(t) = as_table_like(item) {
        for (k, v) in t.iter() {
            walk_free(v, &join(prefix, k), origin, text, eff);
        }
        return;
    }
    if let Some(a) = item.as_array() {
        // 数组元素是 `Value` 而不是 `Item`，单独走一遍宽松转换。
        for (i, v) in a.iter().enumerate() {
            let path = format!("{prefix}[{i}]");
            let (line, col) = v.span().map(|r| line_col(text, r.start)).unwrap_or((1, 1));
            if let Some(val) = lenient_value_of(v) {
                eff.insert(
                    path,
                    Effective {
                        value: val,
                        source: Source::User(origin.to_string()),
                        line: Some(line),
                        col: Some(col),
                    },
                );
            }
        }
        return;
    }
    walk_free_value(item, prefix, origin, text, eff);
}

fn walk_free_value(
    item: &toml_edit::Item,
    path: &str,
    origin: &str,
    text: &str,
    eff: &mut BTreeMap<String, Effective>,
) {
    let (line, col) = span_of_item(item, text);
    if let Some(v) = lenient_value(item) {
        eff.insert(
            path.to_string(),
            Effective {
                value: v,
                source: Source::User(origin.to_string()),
                line: Some(line),
                col: Some(col),
            },
        );
    }
}

fn lenient_value(item: &toml_edit::Item) -> Option<Value> {
    if let Some(b) = item.as_bool() {
        return Some(Value::Bool(b));
    }
    if let Some(i) = item.as_integer() {
        return Some(Value::Int(i));
    }
    if let Some(f) = item.as_float() {
        return Some(Value::Float(f));
    }
    if let Some(s) = item.as_str() {
        return Some(Value::Str(s.to_string()));
    }
    if let Some(a) = item.as_array() {
        let all_str = a.iter().all(|v| v.as_str().is_some());
        if all_str {
            return Some(Value::StrList(
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect(),
            ));
        }
    }
    None
}

/// 标准表与内联表（`when = { every = "30m" }`）走同一套校验。
fn lenient_value_of(v: &toml_edit::Value) -> Option<Value> {
    if let Some(b) = v.as_bool() {
        return Some(Value::Bool(b));
    }
    if let Some(i) = v.as_integer() {
        return Some(Value::Int(i));
    }
    if let Some(f) = v.as_float() {
        return Some(Value::Float(f));
    }
    if let Some(s) = v.as_str() {
        return Some(Value::Str(s.to_string()));
    }
    None
}

fn as_table_like(item: &toml_edit::Item) -> Option<&dyn toml_edit::TableLike> {
    if let Some(t) = item.as_table() {
        return Some(t);
    }
    if let Some(t) = item.as_inline_table() {
        return Some(t);
    }
    None
}

fn describe(item: &toml_edit::Item) -> String {
    if item.is_bool() {
        "bool".into()
    } else if item.is_integer() {
        "int".into()
    } else if item.is_float() {
        "float".into()
    } else if item.is_str() {
        "string".into()
    } else if item.is_array() {
        "array".into()
    } else if item.is_table() || item.is_inline_table() {
        "table".into()
    } else {
        "未知".into()
    }
}

fn convert(item: &toml_edit::Item, kind: Kind) -> Result<Value, String> {
    let bad = |_what: &str| kind.expect();
    match kind {
        Kind::Bool => item.as_bool().map(Value::Bool).ok_or_else(|| bad("bool")),
        Kind::Int => item.as_integer().map(Value::Int).ok_or_else(|| bad("int")),
        Kind::Float => item
            .as_float()
            .or_else(|| item.as_integer().map(|i| i as f64))
            .map(Value::Float)
            .ok_or_else(|| bad("float")),
        Kind::Str => item
            .as_str()
            .map(|s| Value::Str(s.to_string()))
            .ok_or_else(|| bad("string")),
        Kind::Duration | Kind::DurationMs => {
            // 裸数字是最常见的错：直接给"补一个单位"的定向提示，而不是笼统的类型错误
            if let Some(i) = item.as_integer() {
                return Err(format!(
                    "`{i}` 没有单位\n  期望: 补一个单位，例如 \"{i}s\" 或 \"{i}m\""
                ));
            }
            if let Some(f) = item.as_float() {
                return Err(format!(
                    "`{f}` 没有单位\n  期望: 补一个单位，例如 \"{f}s\" 或 \"{f}m\""
                ));
            }
            let s = item.as_str().ok_or_else(|| kind.expect())?;
            let allow_ms = kind == Kind::DurationMs;
            parse_duration(s, allow_ms)
                .map(Value::Duration)
                .map_err(|e| format!("{}\n  期望: {}", e.help, kind.expect()))
        }
        Kind::Ratio => {
            let s = item.as_str().ok_or_else(|| kind.expect())?;
            parse_ratio(s).map(|(n, d)| Value::Ratio(n, d))
        }
        Kind::Enum(allowed) => {
            let s = item.as_str().ok_or_else(|| kind.expect())?;
            if allowed.contains(&s) {
                Ok(Value::Str(s.to_string()))
            } else {
                Err(format!("合法值：{}", allowed.join(" / ")))
            }
        }
        Kind::StrList => {
            let a = item.as_array().ok_or_else(|| kind.expect())?;
            let mut out = Vec::new();
            for v in a.iter() {
                let s = v
                    .as_str()
                    .ok_or_else(|| "数组里每一项都必须是字符串".to_string())?;
                out.push(s.to_string());
            }
            Ok(Value::StrList(out))
        }
    }
}

/// `"1/60"` → (1, 60)。
pub fn parse_ratio(s: &str) -> Result<(i64, i64), String> {
    let (n, d) = s
        .split_once('/')
        .ok_or_else(|| "分数要写成 \"分子/分母\"，例如 \"1/60\"".to_string())?;
    let n: i64 = n.trim().parse().map_err(|_| "分子不是整数".to_string())?;
    let d: i64 = d.trim().parse().map_err(|_| "分母不是整数".to_string())?;
    if d == 0 {
        return Err("分母不能是 0".into());
    }
    if n < 0 {
        return Err("分子不能是负数".into());
    }
    Ok((n, d))
}

fn span_of_item(item: &toml_edit::Item, text: &str) -> (usize, usize) {
    item.span()
        .map(|r| line_col(text, r.start))
        .unwrap_or((1, 1))
}

/// 字节偏移 → (行, 列)，都是 1 基。
fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let upto = &text[..offset.min(text.len())];
    let line = upto.matches('\n').count() + 1;
    let col = upto
        .rfind('\n')
        .map(|i| upto.len() - i)
        .unwrap_or(upto.len() + 1);
    (line, col)
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").to_string()
}
