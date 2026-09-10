//! 跨字段校验：用户最容易错的就是"互引"（主题名、tier 名、阈值与时长）。
//!
//! 职责：在类型对了之后，检查字段之间的关系。所有产出都是 `Diagnostic`，
//! 带着**出错的那个键**的位置——用户改配置时只需要看那一行。
//!
//! 关键决策与为什么：
//! - **互引错误一律 error，坏味道一律 warning**：引用了不存在的主题 → 运行期一定坏；
//!   `[inputs].away` 为空 → 只是"away 层永远无法达标"，可能是有意的（信任模式）。
//! - **`debt_cap` 与长层偿还能力挂钩**：如果上限比一次长休息能还的量还大，
//!   用户就配出了一个**永远还不清的账**——这是本模块存在的最好例子。
//! - 位置信息从生效表里取（哪个键错了就指哪个键），而不是笼统地指向 `[[breaks]]`。
//!
//! 契约：`check` 只读不写，永远不 panic；每条诊断的 `path` 都要能在生效表里找到
//! （唯一例外是整体性问题，用 `<...>` 形式）。
//! 参见 docs/decisions.md「主题与配置」。

use std::collections::{BTreeMap, BTreeSet};

use super::schema::{BUILTIN_THEMES, STRONG_SIGNALS, SUPPRESS_REASONS, THEME_KINDS, TRANSITIONS};
use super::{Config, Diagnostic, Effective, Severity};

fn at(eff: &BTreeMap<String, Effective>, path: &str) -> (Option<usize>, Option<usize>) {
    match eff.get(path) {
        Some(e) => (e.line, e.col),
        None => (None, None),
    }
}

fn err(
    origin: &str,
    eff: &BTreeMap<String, Effective>,
    path: &str,
    message: impl Into<String>,
    help: impl Into<String>,
    out: &mut Vec<Diagnostic>,
) {
    let (line, col) = at(eff, path);
    out.push(Diagnostic {
        severity: Severity::Error,
        file: Some(origin.to_string()),
        line,
        col,
        path: path.to_string(),
        message: message.into(),
        help: help.into(),
    });
}

fn warn(
    origin: &str,
    eff: &BTreeMap<String, Effective>,
    path: &str,
    message: impl Into<String>,
    help: impl Into<String>,
    out: &mut Vec<Diagnostic>,
) {
    let (line, col) = at(eff, path);
    out.push(Diagnostic {
        severity: Severity::Warning,
        file: Some(origin.to_string()),
        line,
        col,
        path: path.to_string(),
        message: message.into(),
        help: help.into(),
    });
}

/// 跑一遍全部跨字段规则。
pub fn check(
    cfg: &Config,
    eff: &BTreeMap<String, Effective>,
    origin: &str,
    out: &mut Vec<Diagnostic>,
) {
    // 1) tier 唯一
    let mut seen: BTreeSet<&'static str> = BTreeSet::new();
    for (i, b) in cfg.breaks.iter().enumerate() {
        if !seen.insert(b.tier.as_str()) {
            err(
                origin,
                eff,
                &format!("breaks[{i}].tier"),
                format!("tier `{}` 重复了", b.tier.as_str()),
                "每层只能出现一次：micro / short / long",
                out,
            );
        }
    }

    // 2) 主题与过场引用存在
    let builtin_themes = BUILTIN_THEMES;
    for (i, b) in cfg.breaks.iter().enumerate() {
        let present_ok =
            cfg.themes.contains_key(&b.present) || builtin_themes.contains(&b.present.as_str());
        if !present_ok {
            err(
                origin,
                eff,
                &format!("breaks[{i}].present"),
                format!("引用了不存在的主题 `{}`", b.present),
                format!(
                    "先在 [themes.{}] 里定义，或改成内置的 {}",
                    b.present,
                    builtin_themes.join(" / ")
                ),
                out,
            );
        }
        for (key, val) in [
            ("transition_in", &b.transition_in),
            ("transition_out", &b.transition_out),
        ] {
            if !TRANSITIONS.contains(&val.as_str()) {
                err(
                    origin,
                    eff,
                    &format!("breaks[{i}].{key}"),
                    format!("未知过场 `{val}`"),
                    format!("合法值：{}", TRANSITIONS.join(" / ")),
                    out,
                );
            }
        }
        // 主题 kind 合法性
        if let Some(t) = cfg.themes.get(&b.present) {
            if !THEME_KINDS.contains(&t.kind.as_str()) {
                err(
                    origin,
                    eff,
                    &format!("themes.{}.kind", b.present),
                    format!("未知主题类型 `{}`", t.kind),
                    format!("合法值：{}", THEME_KINDS.join(" / ")),
                    out,
                );
            }
        }
    }

    // 3) 阈值与时长关系
    for (i, b) in cfg.breaks.iter().enumerate() {
        if b.min_ms > b.duration_ms {
            err(
                origin,
                eff,
                &format!("breaks[{i}].min_duration"),
                "min_duration 大于 duration",
                "达标门槛不能超过计划时长",
                out,
            );
        }
        if b.require_away_ms > b.duration_ms {
            err(
                origin,
                eff,
                &format!("breaks[{i}].require_away"),
                "require_away 大于 duration",
                "要求离席的时间不能超过这次休息本身",
                out,
            );
        }
        if b.accepts_idle && b.enforce == crate::event::Enforce::Away {
            warn(
                origin,
                eff,
                &format!("breaks[{i}].accepts_idle"),
                "away 层采信 idle 弱证据",
                "长休息的义务是离席；建议 accepts_idle = false（否则在工位发呆也算数）",
                out,
            );
        }
    }

    // 4) 债的上限 vs 一次长休息能还清的量（本模块诞生的理由）
    // 一次长休息最多能挣到的信用 = 长层时长 × 高置信度偿还比例。
    let long_cap_s = cfg
        .breaks
        .iter()
        .find(|b| b.tier == crate::event::Tier::Long)
        .map(|b| cfg.ledger.repay_high.apply(b.duration_ms / 1000))
        .unwrap_or(0);
    if long_cap_s > 0 && cfg.ledger.debt_cap_s > long_cap_s {
        warn(
            origin,
            eff,
            "ledger.debt_cap",
            format!(
                "debt_cap({}s) 大于一次长休息能还清的量({}s)",
                cfg.ledger.debt_cap_s, long_cap_s
            ),
            "把 debt_cap 调到不超过 long 层可偿还的信用，否则会出现永远还不清的账",
            out,
        );
    }

    // 5) 理由：非空且唯一
    if cfg.interaction.reasons.is_empty() {
        err(
            origin,
            eff,
            "interaction.reasons",
            "理由列表为空",
            "跳过必须选理由；至少给一条，例如 [\"开会\"]",
            out,
        );
    } else {
        let mut uniq = BTreeSet::new();
        for r in &cfg.interaction.reasons {
            if !uniq.insert(r) {
                err(
                    origin,
                    eff,
                    "interaction.reasons",
                    format!("理由重复：`{r}`"),
                    "理由芯片重复会让人分不清，也会污染统计",
                    out,
                );
            }
        }
    }
    match parse_skip_reason_policy(&cfg.interaction.skip_reason) {
        Ok(()) => {}
        Err(help) => err(
            origin,
            eff,
            "interaction.skip_reason",
            format!("无法解析 `{}`", cfg.interaction.skip_reason),
            help,
            out,
        ),
    }

    // 6) 离席信号名必须在枚举内（只认强信号）
    for s in &cfg.inputs.away {
        if !STRONG_SIGNALS.contains(&s.as_str()) {
            err(
                origin,
                eff,
                "inputs.away",
                format!("`{s}` 不是强信号"),
                format!(
                    "`[inputs].away` 只放永远成立、不可被否决的信号：{}",
                    STRONG_SIGNALS.join(" / ")
                ),
                out,
            );
        }
    }
    if cfg.inputs.away.is_empty() {
        warn(
            origin,
            eff,
            "inputs.away",
            "没有配置任何强信号",
            "enforce = away 的层将永远无法达标（信任模式下可以接受，但要知道）",
            out,
        );
    }

    // 6b) 抑制原因：必须在枚举内，且不许把强信号写进来
    //（锁屏/熄屏时本来就不该提示，写进抑制列表只是噪音；而且会让人误以为
    // "抑制"与"离席证据"是一回事）
    for r in &cfg.inputs.suppress {
        if STRONG_SIGNALS.contains(&r.as_str()) {
            err(
                origin,
                eff,
                "inputs.suppress",
                format!("`{r}` 是强信号，不能当抑制原因"),
                "锁屏/熄屏时本来就不提示；抑制只表达\"别打扰\"",
                out,
            );
        } else if !SUPPRESS_REASONS.contains(&r.as_str()) {
            err(
                origin,
                eff,
                "inputs.suppress",
                format!("未知的抑制原因 `{r}`"),
                format!("合法值：{}", SUPPRESS_REASONS.join(" / ")),
                out,
            );
        }
    }

    // 6c) 永远触发不了的 when 条件
    for (i, b) in cfg.breaks.iter().enumerate() {
        if let Some(d) = b.when.debt_over_ms {
            if d > cfg.ledger.debt_cap_s * 1000 {
                warn(
                    origin,
                    eff,
                    &format!("breaks[{i}].when.debt_over"),
                    format!(
                        "debt_over({}s) 大于 debt_cap({}s)，永远触发不了",
                        d / 1000,
                        cfg.ledger.debt_cap_s
                    ),
                    "把 debt_over 调到不超过 debt_cap，或改大 debt_cap",
                    out,
                );
            }
        }
    }

    // 7) data_dir 可写
    if let Some(dir) = expand_home(&cfg.general.data_dir) {
        if let Err(e) = std::fs::create_dir_all(&dir) {
            warn(
                origin,
                eff,
                "general.data_dir",
                format!("目录不可写：{e}"),
                format!("检查 {} 是否存在且可写", dir.display()),
                out,
            );
        }
    }
}

/// `always` / `off` / `after:N`
pub fn parse_skip_reason_policy(s: &str) -> Result<(), String> {
    match s {
        "always" | "off" => Ok(()),
        _ => match s.strip_prefix("after:") {
            Some(n) if n.parse::<u32>().is_ok() => Ok(()),
            _ => Err("写成 always / off / after:N（N 是正整数）".into()),
        },
    }
}

fn expand_home(s: &str) -> Option<std::path::PathBuf> {
    if let Some(rest) = s.strip_prefix("~/") {
        let home = std::env::var_os("HOME")?;
        Some(std::path::Path::new(&home).join(rest))
    } else if s.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(s))
    }
}
