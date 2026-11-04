//! 自适应策略：跳过率高就**降门槛**，不是加惩罚。
//!
//! 职责：`adapt(历史事件, 策略, now) -> AdaptResult`——从最近的休息记录里算出
//! 一个作用在触发阈值上的缩放系数。
//!
//! 关键决策与为什么：
//! - **只降不升**：`scale ≤ 1` 是硬约束。跳过率高说明"提醒来得不是时候"，
//!   人抗拒休息的头号原因是"被从半句话中间打断"（BRIEF §2.3），所以正确的
//!   反应是缩短间隔、降低门槛，让人更容易在自然停顿处接住它。
//!   想加时只有 `schedule::escalate_*` 那条**有界**通道，而且只对连续跳过生效。
//! - **有界**：`scale ∈ [min_scale, 1]`，不会因为一天没休息就把间隔压成 0。
//! - **窗口化**：只看最近 `window`，否则上周的坏日子会永远跟着你。
//! - 纯函数：同样的事件流永远同样的结果，可回放检验。
//!
//! 契约：`adapt` 不产生副作用；`AdaptResult.scale` 直接喂给
//! `SchedulePolicy::threshold_scale`。参见 docs/explanation/decisions.md、docs/explanation/break-lifecycle.md。

use crate::clock::Millis;
use crate::event::{Event, EventKind};
use crate::ledger::Ratio;

/// 自适应参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdaptPolicy {
    /// 统计窗口（毫秒）。
    pub window_ms: i64,
    /// 缩放下限。
    pub min_scale: Ratio,
}

impl Default for AdaptPolicy {
    fn default() -> Self {
        Self {
            window_ms: 24 * 60 * 60 * 1000,
            min_scale: Ratio::new(1, 2),
        }
    }
}

/// 一次自适应的结果（同时给出证据，方便周报解释"为什么这周提醒变勤了"）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdaptResult {
    /// 作用在触发阈值上的缩放系数（≤ 1）。
    pub scale: Ratio,
    /// 窗口内看到的结算次数。
    pub considered: u32,
    /// 其中跳过次数。
    pub skipped: u32,
    /// 跳过率（0..=1）。
    pub rate: f64,
}

/// 窗口内的 (结算数, 跳过数)。`BreakSettled{outcome: Skipped}` 与
/// `BreakSkipped` 都算跳过——前者是流程走完但被跳过，后者是直接跳过。
pub fn skip_stats(events: &[Event], since_ms: Millis, until_ms: Millis) -> (u32, u32) {
    let mut considered = 0;
    let mut skipped = 0;
    for e in events {
        if e.at_ms < since_ms || e.at_ms > until_ms {
            continue;
        }
        match &e.kind {
            EventKind::BreakSettled { outcome, .. } => {
                considered += 1;
                if *outcome == crate::event::Outcome::Skipped {
                    skipped += 1;
                }
            }
            EventKind::BreakSkipped { .. } => {
                considered += 1;
                skipped += 1;
            }
            _ => {}
        }
    }
    (considered, skipped)
}

/// 从最近 `window` 的休息记录算门槛缩放。
pub fn adapt(events: &[Event], policy: &AdaptPolicy, now_ms: Millis) -> AdaptResult {
    let (considered, skipped) = skip_stats(events, now_ms - policy.window_ms, now_ms);
    let rate = if considered == 0 {
        0.0
    } else {
        skipped as f64 / considered as f64
    };
    // scale = 1 - rate，用整数分数表达（千分位），再夹到 [min_scale, 1]。
    let num = ((1.0 - rate) * 1000.0).round() as i64;
    let mut scale = Ratio::new(num.clamp(0, 1000), 1000).reduced();
    if scale.num * policy.min_scale.den < policy.min_scale.num * scale.den {
        scale = policy.min_scale;
    }
    AdaptResult {
        scale,
        considered,
        skipped,
        rate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{MIN, SEC};
    use crate::event::{Event, Outcome, Tier};

    const T0: Millis = 1_700_000_000_000;

    fn settled(at: Millis, outcome: Outcome) -> Event {
        Event::new(
            at,
            EventKind::BreakSettled {
                break_id: format!("b{at}"),
                tier: Tier::Short,
                outcome,
                actual_s: 90,
                away_s: 90,
                idle_s: 0,
                confidence: crate::event::Confidence::High,
            },
        )
    }

    fn skipped(at: Millis) -> Event {
        Event::break_skipped_user(at, format!("b{at}"), Tier::Short, "开会").unwrap()
    }

    #[test]
    fn no_history_means_no_change() {
        let r = adapt(&[], &AdaptPolicy::default(), T0);
        assert_eq!(r.scale, Ratio::ONE);
        assert_eq!(r.considered, 0);
    }

    #[test]
    fn adapt_is_monotone_bounded_and_only_shrinks() {
        let p = AdaptPolicy::default();
        let mut prev = Ratio::new(2, 1); // 故意从一个"大于 1"的哨兵开始
        for skips in 0..=6u32 {
            let total = 6u32;
            let mut ev = Vec::new();
            for i in 0..total {
                let at = T0 - (i as i64) * MIN;
                ev.push(if i < skips {
                    skipped(at)
                } else {
                    settled(at, Outcome::Done)
                });
            }
            let r = adapt(&ev, &p, T0);
            assert!(r.scale.num <= r.scale.den, "永远不升：{:?}", r.scale);
            assert!(
                r.scale.num * p.min_scale.den >= p.min_scale.num * r.scale.den,
                "有下界：{:?}",
                r.scale
            );
            assert!(
                r.scale.num * prev.den <= prev.num * r.scale.den,
                "跳得越多越短：{} -> {}",
                prev.num as f64 / prev.den as f64,
                r.scale.num as f64 / r.scale.den as f64
            );
            prev = r.scale;
        }
        // 全跳时贴到下界
        let all_skipped: Vec<Event> = (0..6).map(|i| skipped(T0 - i as i64 * MIN)).collect();
        assert_eq!(adapt(&all_skipped, &p, T0).scale, p.min_scale);
    }

    #[test]
    fn window_excludes_old_skips() {
        let p = AdaptPolicy {
            window_ms: 60 * MIN,
            ..AdaptPolicy::default()
        };
        // 两小时前的一次跳过不该影响今天
        let ev = vec![skipped(T0 - 120 * MIN), settled(T0 - MIN, Outcome::Done)];
        let r = adapt(&ev, &p, T0);
        assert_eq!(r.skipped, 0);
        assert_eq!(r.scale, Ratio::ONE);
    }

    #[test]
    fn skip_stats_counts_both_event_shapes() {
        let ev = vec![
            settled(T0, Outcome::Skipped),
            skipped(T0 + SEC),
            settled(T0 + 2 * SEC, Outcome::Done),
        ];
        let (considered, skipped) = skip_stats(&ev, T0 - 1, T0 + 10 * SEC);
        assert_eq!((considered, skipped), (3, 2));
        assert_eq!(skip_stats(&ev, T0 - 1, T0 + SEC).0, 2, "窗口是闭区间两端");
    }

    #[test]
    fn adapt_is_deterministic() {
        let ev = vec![skipped(T0), settled(T0 + MIN, Outcome::Done)];
        let p = AdaptPolicy::default();
        assert_eq!(adapt(&ev, &p, T0), adapt(&ev, &p, T0));
    }
}
