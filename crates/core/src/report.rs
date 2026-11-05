//! 周报：把事件流读成"M0 到底成不成立"。
//!
//! 职责：`build(events, policy, initial_trusted_mode) -> Report` 是**纯函数**——
//! 同一条事件流永远同一份报告，可回放、可 golden 测试。
//!
//! 关键决策与为什么：
//! - **按 `trusted_mode` 分段**（基线 / 干预两列）。单列绝对值回答不了"M0 成不成立"：
//!   跳过率 40% 是好是坏？必须和"没有任何摩擦时的自然行为"对照。分段依据是
//!   `ConfigReloaded` 里 `policy.trusted_mode` 的 diff——所以那个事件必须带载荷。
//! - **三条结论直接给判定**（A1/A2/A3），不只给数字。数字再多，读不出结论就是没交付。
//! - **数据质量单独一节**：`rejected_overlaps > 0` 是采集层区间划分出错的**告警**，
//!   不是正常现象；不显眼地列出来，用户会把脏数据当成行为结论。
//! - 债的"时长/峰值"用固定步长对账本取样（`reduce` 是纯的）——一周的数据在这个步长下
//!   是几千次前缀折叠，毫秒级。
//!
//! 契约：不写库、不改事件；只读 + 计算。参见 docs/how-to/run-a-week.md。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::clock::{Millis, VirtualClock, MIN};
use crate::event::{Event, EventKind, Outcome};
use crate::ledger::{reduce, LedgerPolicy};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// `trusted_mode = true`：只记账不阻拦（自然行为样本）。
    Baseline,
    /// `trusted_mode = false`：有摩擦（干预期）。
    Intervention,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Mode::Baseline => "基线（只记账）",
            Mode::Intervention => "干预（严格）",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    /// 债 > 0 的累计时长（毫秒）。
    pub debt_positive_ms: i64,
    /// 债的峰值（秒）。
    pub debt_peak_s: i64,
    /// 债被清空的次数（从 >0 掉到 0）。
    pub debt_cleared: u32,
    /// 债被清空时**有强证据**（离席）的次数。
    pub debt_cleared_with_away: u32,

    pub breaks_done: u32,
    pub breaks_partial: u32,
    pub skips: u32,
    /// 用户选的跳过理由分布。
    pub reasons: BTreeMap<String, u32>,
    /// 系统/应急路径的次数（`forced` / `emergency`）。
    pub skips_forced: u32,

    /// 强证据离席：次数与总时长。
    pub away_strong: u32,
    pub away_strong_s: i64,
    /// 只拿到半额（弱证据 / 计划内 idle）的次数。
    pub away_weak: u32,

    /// `unrested_s` 的最大值（秒）——周报头号数字。
    pub unrested_max_s: i64,

    /// 预告后按 F8 推后的次数。
    pub postpones: u32,
    /// 长按结束键提前收工的次数。
    pub hold_ends: u32,

    /// 抑制次数与原因分布（解释"今天为什么只提醒了 N 次"）。
    pub suppressions: u32,
    pub suppression_reasons: BTreeMap<String, u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Quality {
    /// **> 0 就是采集层区间划分出错**（不是正常现象）。
    pub rejected_overlaps: u32,
    pub theme_timeouts: u32,
    pub session_closed: u32,
    pub config_reloads: u32,
    /// 配置改动的键列表（"哪天开始变严格"从这读）。
    pub config_changes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Verdict {
    pub pass: bool,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub mode: Mode,
    pub from_ms: Millis,
    pub to_ms: Millis,
    pub metrics: Metrics,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub segments: Vec<Segment>,
    pub quality: Quality,
    /// A1：债只在被验证的休息后减少。
    pub a1: Verdict,
    /// A2：关掉 UI ≠ 义务解除。
    pub a2: Verdict,
    /// A3：跳过必须带理由。
    pub a3: Verdict,
}

/// 从事件流推出模式分段：初始模式 + 每次 `policy.trusted_mode` 变更。
fn segments_of(events: &[Event], initial: bool) -> Vec<(Mode, Millis, Millis)> {
    let mut mode = if initial {
        Mode::Baseline
    } else {
        Mode::Intervention
    };
    let mut out: Vec<(Mode, Millis, Millis)> = Vec::new();
    let mut start = events.first().map(|e| e.at_ms).unwrap_or(0);
    for e in events {
        if let EventKind::ConfigReloaded { changes } = &e.kind {
            let changed = changes
                .iter()
                .find(|c| c.key == "policy.trusted_mode")
                .map(|c| c.new_value.as_str());
            let next = match changed {
                Some("true") => Some(Mode::Baseline),
                Some("false") => Some(Mode::Intervention),
                _ => None,
            };
            if let Some(next) = next {
                if next != mode {
                    out.push((mode, start, e.at_ms));
                    mode = next;
                    start = e.at_ms;
                }
            }
        }
    }
    let end = events.last().map(|e| e.at_ms).unwrap_or(start);
    out.push((mode, start, end));
    out
}

/// 一段事件流上的指标。`policy` 用于债的取样。
fn metrics_of(events: &[Event], policy: &LedgerPolicy, from: Millis, to: Millis) -> Metrics {
    let mut m = Metrics::default();

    // 死区间：两条事件之间的间隔超过账本上限（关机、休眠、进程被杀）。
    // 那段时间没有任何证据，不能算进「债 > 0 的时长」——否则一次 55 天的关机
    // 会把报告写成"欠了 1334 小时"。
    let dead: Vec<(Millis, Millis)> = {
        let cap = policy.max_work_span_s.max(0) * 1000;
        let mut v = Vec::new();
        if cap > 0 {
            for w in events.windows(2) {
                if w[1].at_ms - w[0].at_ms > cap {
                    v.push((w[0].at_ms, w[1].at_ms));
                }
            }
        }
        v
    };
    let in_dead = |t: Millis| dead.iter().any(|(a, b)| t >= *a && t < *b);

    // 债：固定步长取样（reduce 是纯的）
    let step = 5 * MIN;
    let mut prev_debt = 0i64;
    let mut prev_away = 0i64;
    // 跨天会把当天计数与债清零（`carry_over = false`）。那不是"还清了"，
    // 不能算进 A1 的"债被清空"——否则每天零点都会记一次无离席的清空。
    // 注意：账本是在**处理事件**时跨天的，所以比较的是"最后一条已处理事件所在的本地日"，
    // 不是取样时刻所在的日（凌晨后的第一个事件才会触发跨天）。
    let off = i64::from(policy.utc_offset_min) * 60 * 1000;
    let day_of = |t: Millis| (t + off).div_euclid(crate::clock::DAY);
    let mut prev_day = day_of(from);
    let mut t = from;
    while t <= to + step {
        let clock = VirtualClock::new(t);
        let upto: Vec<Event> = events.iter().filter(|e| e.at_ms <= t).cloned().collect();
        let bal = reduce(&upto, policy, &clock);
        if bal.debt_s > 0 && !in_dead(t) {
            m.debt_positive_ms += step.min(to - t + 1).max(0);
        }
        m.debt_peak_s = m.debt_peak_s.max(bal.debt_s);
        let day = upto.last().map(|e| day_of(e.at_ms)).unwrap_or(day_of(t));
        if prev_debt > 0 && bal.debt_s == 0 && day == prev_day {
            m.debt_cleared += 1;
            if bal.away_s > prev_away {
                m.debt_cleared_with_away += 1;
            }
        }
        prev_day = day;
        prev_debt = bal.debt_s;
        prev_away = bal.away_s;
        m.unrested_max_s = m.unrested_max_s.max(bal.unrested_s);
        t += step;
    }

    for e in events.iter().filter(|e| e.at_ms >= from && e.at_ms <= to) {
        match &e.kind {
            EventKind::BreakSettled {
                outcome, away_s, ..
            } => {
                match outcome {
                    Outcome::Done => m.breaks_done += 1,
                    Outcome::Partial => m.breaks_partial += 1,
                    Outcome::Skipped => m.skips += 1,
                }
                if *away_s > 0 {
                    m.away_strong += 1;
                    m.away_strong_s += away_s;
                } else {
                    m.away_weak += 1;
                }
            }
            EventKind::BreakSkipped { reason, .. } => {
                m.skips += 1;
                match reason.source() {
                    "user" => {
                        *m.reasons.entry(reason.id().to_string()).or_insert(0) += 1;
                    }
                    // "我不想等"单列：它是摩擦是否过高的指标，不是"用户有原因"
                    "hold_end" => m.hold_ends += 1,
                    _ => {
                        m.skips_forced += 1;
                        *m.reasons.entry(reason.id().to_string()).or_insert(0) += 1;
                    }
                }
            }
            EventKind::AwayObserved {
                away_s,
                strong,
                idle_s,
                ..
            } => {
                if *strong || *away_s > 0 {
                    m.away_strong += 1;
                    m.away_strong_s += away_s.max(&0);
                } else if *idle_s > 0 {
                    m.away_weak += 1;
                }
            }
            EventKind::BreakPostponed { .. } => m.postpones += 1,
            EventKind::BreakSuppressed { reason } => {
                m.suppressions += 1;
                *m.suppression_reasons.entry(reason.clone()).or_insert(0) += 1;
            }
            _ => {}
        }
    }
    m
}

/// 生成周报。
pub fn build(events: &[Event], policy: &LedgerPolicy, initial_trusted_mode: bool) -> Report {
    let segs = segments_of(events, initial_trusted_mode);
    let segments: Vec<Segment> = segs
        .iter()
        .map(|(mode, from, to)| Segment {
            mode: *mode,
            from_ms: *from,
            to_ms: *to,
            metrics: metrics_of(events, policy, *from, *to),
        })
        .collect();

    // 数据质量
    let mut q = Quality::default();
    for e in events {
        match &e.kind {
            EventKind::ThemeTimeout { .. } => q.theme_timeouts += 1,
            EventKind::SessionClosed { .. } => q.session_closed += 1,
            EventKind::ConfigReloaded { changes } => {
                q.config_reloads += 1;
                for c in changes {
                    q.config_changes
                        .push(format!("{}: {} → {}", c.key, c.old_value, c.new_value));
                }
            }
            _ => {}
        }
    }
    {
        let clock = VirtualClock::new(events.last().map(|e| e.at_ms).unwrap_or(0));
        let bal = reduce(events, policy, &clock);
        q.rejected_overlaps = bal.rejected_overlaps;
    }

    // A1：干预期里债真的被清过，且清空集中在"有强证据"的休息之后
    let intervention = segments.iter().find(|s| s.mode == Mode::Intervention);
    let a1 = match intervention {
        None => Verdict {
            pass: false,
            detail: "没有干预期数据（一周里没切到 trusted_mode = false）".into(),
        },
        Some(s) => {
            let m = &s.metrics;
            Verdict {
                pass: m.debt_cleared > 0 && m.debt_cleared_with_away > 0,
                detail: format!(
                    "债被信用清空 {} 次，其中 {} 次伴随新离席证据（强证据离席 {} 次 / {}）",
                    m.debt_cleared,
                    m.debt_cleared_with_away,
                    m.away_strong,
                    hhmm(m.away_strong_s)
                ),
            }
        }
    };

    // A2：跳过/超时发生时债是否为 0 —— "关掉 UI ≠ 义务解除" 的直接证据
    let mut skips_with_debt = 0u32;
    let mut skips_total = 0u32;
    for e in events {
        let is_skip = matches!(
            &e.kind,
            EventKind::BreakSkipped { .. }
                | EventKind::BreakSettled {
                    outcome: Outcome::Skipped,
                    ..
                }
        );
        if !is_skip {
            continue;
        }
        skips_total += 1;
        let clock = VirtualClock::new(e.at_ms);
        let upto: Vec<Event> = events
            .iter()
            .filter(|x| x.at_ms <= e.at_ms)
            .cloned()
            .collect();
        if reduce(&upto, policy, &clock).debt_s > 0 {
            skips_with_debt += 1;
        }
    }
    let a2 = Verdict {
        pass: skips_total > 0 && skips_with_debt > 0,
        detail: format!(
            "{skips_with_debt}/{skips_total} 次跳过发生在 debt > 0 时（若为 0/0 说明这一周没有跳过事件）"
        ),
    };

    // A3：理由非空 + 用户理由 vs 系统路径
    let (user, forced) = segments.iter().fold((0u32, 0u32), |acc, s| {
        (
            acc.0
                + s.metrics
                    .reasons
                    .iter()
                    .filter(|(k, _)| !is_system_reason(k))
                    .map(|(_, v)| *v)
                    .sum::<u32>(),
            acc.1 + s.metrics.skips_forced,
        )
    });
    let empty_reasons = events
        .iter()
        .filter(|e| matches!(&e.kind, EventKind::BreakSkipped { reason, .. } if reason.id().trim().is_empty()))
        .count();
    let a3 = Verdict {
        pass: empty_reasons == 0,
        detail: format!(
            "空理由 {empty_reasons} 条（应恒为 0）；用户选的理由 {user} 次 vs 系统路径 {forced} 次"
        ),
    };

    Report {
        segments,
        quality: q,
        a1,
        a2,
        a3,
    }
}

fn is_system_reason(id: &str) -> bool {
    id == crate::event::REASON_EMERGENCY || id == crate::event::REASON_FORCED
}

/// 毫秒时间戳 → `MM-DD HH:MM`（UTC；不引入时区库，报告只用于人读）。
fn stamp(at_ms: Millis) -> String {
    let secs = at_ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant 的 civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let _ = y;
    format!("{m:02}-{d:02} {:02}:{:02}", rem / 3600, (rem / 60) % 60)
}

fn hhmm(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 3600 {
        format!("{}h{:02}m", s / 3600, (s / 60) % 60)
    } else if s >= 60 {
        format!("{}m{:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

/// 渲染成一屏能读完的文本。
pub fn render(r: &Report) -> String {
    let mut out = String::new();
    out.push_str("== 喘息 / Recoup 周报 ==\n\n");
    for s in &r.segments {
        let m = &s.metrics;
        out.push_str(&format!(
            "[{}] {} → {}\n",
            s.mode.label(),
            stamp(s.from_ms),
            stamp(s.to_ms)
        ));
        out.push_str(&format!(
            "  债：>0 时长 {} · 峰值 {}s · 被清空 {} 次（其中 {} 次伴随离席）\n",
            hhmm(m.debt_positive_ms / 1000),
            m.debt_peak_s,
            m.debt_cleared,
            m.debt_cleared_with_away
        ));
        out.push_str(&format!(
            "  跳过：{} 次（用户理由 {}，系统路径 {}）· 完成 {} / 部分 {}\n",
            m.skips,
            m.reasons
                .iter()
                .filter(|(k, _)| !is_system_reason(k))
                .map(|(k, v)| format!("{k}×{v}"))
                .collect::<Vec<_>>()
                .join(" "),
            m.skips_forced,
            m.breaks_done,
            m.breaks_partial
        ));
        out.push_str(&format!(
            "  离席：强证据 {} 次 / {} · 弱证据 {} 次\n",
            m.away_strong,
            hhmm(m.away_strong_s),
            m.away_weak
        ));
        out.push_str(&format!(
            "  最长连续未有效休息：{}\n",
            hhmm(m.unrested_max_s)
        ));
        out.push_str(&format!(
            "  响应：推后 {} 次 · 长按提前结束 {} 次\n",
            m.postpones, m.hold_ends
        ));
        out.push_str(&format!(
            "  抑制：{} 次（{}）\n\n",
            m.suppressions,
            m.suppression_reasons
                .iter()
                .map(|(k, v)| format!("{k}×{v}"))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    out.push_str("== 结论（M0 的验收）==\n");
    for (name, v) in [
        ("A1 债只在被验证的休息后减少", &r.a1),
        ("A2 关掉 UI ≠ 义务解除", &r.a2),
        ("A3 跳过必须带理由", &r.a3),
    ] {
        out.push_str(&format!(
            "  [{}] {name}：{}\n",
            if v.pass { "通过" } else { "未通过" },
            v.detail
        ));
    }
    out.push_str("\n== 数据质量 ==\n");
    let q = &r.quality;
    out.push_str(&format!(
        "  区间重叠被拒 {}（**>0 就是采集层区间划分出错**）· 主题超时 {} · 会话边界 {} · 配置重载 {}\n",
        q.rejected_overlaps, q.theme_timeouts, q.session_closed, q.config_reloads
    ));
    for c in &q.config_changes {
        out.push_str(&format!("  配置变更：{c}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Confidence, SkipReason, Tier};

    const T0: Millis = 1_700_000_000_000;

    fn work(from: Millis, secs: i64) -> Vec<Event> {
        vec![
            Event::new(
                from,
                EventKind::WorkStarted {
                    session_id: "s".into(),
                },
            ),
            Event::new(
                from + secs * 1000,
                EventKind::WorkEnded {
                    session_id: "s".into(),
                },
            ),
        ]
    }

    fn settle(at: Millis, away_s: i64) -> Event {
        Event::new(
            at,
            EventKind::BreakSettled {
                break_id: format!("b{at}"),
                tier: Tier::Short,
                outcome: Outcome::Done,
                actual_s: 90,
                away_s,
                idle_s: 0,
                confidence: Confidence::High,
            },
        )
    }

    fn reload(at: Millis, key: &str, old: &str, new: &str) -> Event {
        Event::new(
            at,
            EventKind::ConfigReloaded {
                changes: vec![crate::event::ConfigChange {
                    key: key.into(),
                    old_value: old.into(),
                    new_value: new.into(),
                }],
            },
        )
    }

    #[test]
    fn segments_follow_trusted_mode_changes() {
        let mut ev = vec![reload(T0, "policy.trusted_mode", "true", "false")];
        ev.extend(work(T0 + MIN, 60 * 60));
        let r = build(&ev, &LedgerPolicy::default(), true);
        assert_eq!(r.segments.len(), 2);
        assert_eq!(r.segments[0].mode, Mode::Baseline);
        assert_eq!(r.segments[1].mode, Mode::Intervention);
        assert!(r.quality.config_changes[0].contains("policy.trusted_mode"));
    }

    #[test]
    fn a1_requires_debt_actually_cleared_with_evidence() {
        // 干预期：工作一小时 → 一次带离席的休息 → 债被清空
        let mut ev = vec![reload(T0, "policy.trusted_mode", "true", "false")];
        ev.extend(work(T0 + MIN, 60 * 60));
        ev.push(settle(T0 + 61 * MIN, 300));
        let r = build(&ev, &LedgerPolicy::default(), true);
        assert!(r.a1.pass, "{}", r.a1.detail);
        assert!(r.segments[1].metrics.debt_cleared >= 1);
        assert!(r.segments[1].metrics.debt_cleared_with_away >= 1);
    }

    #[test]
    fn a2_skip_happens_while_debt_is_positive() {
        let mut ev = work(T0, 60 * 60);
        ev.push(Event::break_skipped_user(T0 + 60 * MIN, "b1", Tier::Short, "开会").unwrap());
        let r = build(&ev, &LedgerPolicy::default(), false);
        assert!(r.a2.pass, "{}", r.a2.detail);
        assert_eq!(r.segments[0].metrics.skips, 1);
        assert_eq!(r.segments[0].metrics.reasons["开会"], 1);
    }

    #[test]
    fn a3_flags_system_paths_separately_and_no_empty_reasons() {
        let mut ev = work(T0, 30 * 60);
        ev.push(Event::break_skipped_system(
            T0 + 30 * MIN,
            "b1",
            Tier::Long,
            SkipReason::Emergency,
        ));
        let r = build(&ev, &LedgerPolicy::default(), false);
        assert!(r.a3.pass, "{}", r.a3.detail);
        assert_eq!(r.segments[0].metrics.skips_forced, 1);
        assert!(r.a3.detail.contains("系统路径 1 次"));
    }

    #[test]
    fn quality_surfaces_overlap_rejections() {
        // 两条重叠的自发离席 → rejected_overlaps 必须显眼
        let mut ev = work(T0, 3 * 60 * 60);
        for i in 0..2 {
            ev.push(Event::new(
                T0 + 3 * 60 * 60 + i * 1000,
                EventKind::AwayObserved {
                    occurrence_id: format!("o{i}"),
                    from_ms: T0 + 3 * 60 * 60,
                    to_ms: T0 + 3 * 60 * 60 + 30 * 60 * 1000,
                    away_s: 30 * 60,
                    idle_s: 0,
                    confidence: Confidence::High,
                    source: "session_locked".into(),
                    strong: true,
                },
            ));
        }
        let r = build(&ev, &LedgerPolicy::default(), false);
        assert_eq!(r.quality.rejected_overlaps, 1);
        assert!(render(&r).contains("采集层区间划分出错"));
    }

    #[test]
    fn report_is_deterministic() {
        let ev = work(T0, 60 * 60);
        let a = build(&ev, &LedgerPolicy::default(), false);
        let b = build(&ev, &LedgerPolicy::default(), false);
        assert_eq!(a, b);
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    use crate::clock::HOUR;
    use crate::event::Tier;

    const T0: Millis = 1_700_000_000_000;

    #[test]
    fn a_dead_gap_is_not_counted_as_debt_positive_time() {
        // 现场：09-10 写了 WorkStarted，进程被杀；11-04 重启。中间 55 天没有任何事件。
        // 报告曾把这段写成"欠债 1334 小时"。
        let p = LedgerPolicy::default();
        let mut ev = vec![Event::new(
            T0,
            EventKind::WorkStarted {
                session_id: "s1".into(),
            },
        )];
        ev.push(Event::new(
            T0 + 55 * 24 * HOUR,
            EventKind::WorkStarted {
                session_id: "s2".into(),
            },
        ));
        let r = build(&ev, &p, false);
        let m = &r.segments[0].metrics;
        assert!(
            m.debt_positive_ms <= 5 * 24 * HOUR,
            "死区间的时长不该算进来：{}h",
            m.debt_positive_ms / HOUR
        );
        assert!(
            m.unrested_max_s <= p.max_work_span_s + 60,
            "连续未有效休息同样被截断：{}",
            m.unrested_max_s
        );
    }

    #[test]
    fn a_midnight_reset_is_not_a_repayment() {
        // `carry_over = false` 时零点会把债清零。那不是"还清了"，
        // 不能记成 A1 的"债被清空"（否则每天零点都会记一次无离席的清空）。
        let p = LedgerPolicy {
            utc_offset_min: 0,
            ..LedgerPolicy::default()
        };
        let day2 = T0 + crate::clock::DAY + HOUR;
        let mut ev = vec![Event::new(
            T0,
            EventKind::WorkStarted {
                session_id: "s1".into(),
            },
        )];
        // 相邻两天各写一条事件，让账本在事件上跨天
        ev.push(Event::new(day2, EventKind::Hydration { ml: 250.0 }));
        let r = build(&ev, &p, false);
        assert_eq!(
            r.segments[0].metrics.debt_cleared, 0,
            "跨天清零不是信用清空"
        );
    }

    #[test]
    fn a_settle_with_credit_counts_as_a_repayment() {
        let p = LedgerPolicy::default();
        let mut ev = vec![Event::new(
            T0,
            EventKind::WorkStarted {
                session_id: "s1".into(),
            },
        )];
        ev.push(Event::new(
            T0 + 30 * 60_000,
            EventKind::BreakSettled {
                break_id: "b1".into(),
                tier: Tier::Short,
                outcome: Outcome::Done,
                actual_s: 90,
                away_s: 90,
                idle_s: 0,
                confidence: crate::event::Confidence::High,
            },
        ));
        let r = build(&ev, &p, false);
        assert!(
            r.segments[0].metrics.debt_cleared >= 1,
            "有效休息清空债应被记到"
        );
    }
}
