//! 谷底契约：**睁眼只在主题画出至少一帧之后**。
//!
//! 职责：把"谷底（黑屏）什么时候可以结束"变成纯判定。
//!
//! 关键决策与为什么：
//! - **不要平铺超时**：内容页可以在虹膜收拢的黑屏期里慢慢加载——这正是虹膜存在的意义。
//!   所以"到点就睁眼"是错的：未就绪时应当**延长谷底**（继续黑），而不是睁眼看见空白。
//! - **"睁眼看见空白"是最伤信任的失败**：用户会以为程序坏了。宁可多黑 800ms。
//! - 延长的上限到了就**降级到 dim/none** 并记 `theme_timeout`：休息照常、记账照常
//!   （A6 不变）——绝不让主题把休息卡死。
//! - 判定是纯函数，所以"10 次连续休息的 p50/p95"可以被回放/单测，不靠现场肉眼。
//!
//! 契约：`decide` 只回答"这一刻该做什么"，不产生副作用；调用方按结果
//! `Stay`（继续休息）/`Extend`（继续黑）/`Open`（开始舒张）/`Degrade`（降级）。
//! 参见 docs/explanation/decisions.md「主题与配置」、docs/explanation/design.md。

use serde::{Deserialize, Serialize};

use crate::clock::Millis;

/// 谷底阶段的判定。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenDecision {
    /// 休息还没到点：继续。
    Stay,
    /// 到点了但主题没就绪：继续黑（延长谷底）。
    Extend,
    /// 可以开始舒张（睁眼）。
    Open,
    /// 延长也到顶了：降级到 dim/none，照常结束这次休息。
    Degrade,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TroughPlan {
    /// 谷底最多延长多久（毫秒）。
    pub max_extension_ms: i64,
}

impl Default for TroughPlan {
    fn default() -> Self {
        Self {
            max_extension_ms: 800,
        }
    }
}

/// 这一刻该做什么。
///
/// - `now_ms`：现在
/// - `rest_ends_at_ms`：这次休息的计划结束时刻
/// - `theme_ready_at_ms`：主题报告"首帧已渲染"的时刻（`None` = 还没就绪）
pub fn decide(
    now_ms: Millis,
    rest_ends_at_ms: Millis,
    theme_ready_at_ms: Option<Millis>,
    plan: &TroughPlan,
) -> OpenDecision {
    if now_ms < rest_ends_at_ms {
        return OpenDecision::Stay;
    }
    if theme_ready_at_ms.is_some() {
        return OpenDecision::Open;
    }
    if now_ms < rest_ends_at_ms.saturating_add(plan.max_extension_ms.max(0)) {
        return OpenDecision::Extend;
    }
    OpenDecision::Degrade
}

/// 连续多次休息的就绪表现（bench 的 p50/p95 用它算）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TroughStats {
    /// 本次样本里发生延长的次数。
    pub extensions: u32,
    /// 降级次数。
    pub degraded: u32,
}

/// 百分位（p50 / p95）。空样本返回 None；只有 1 个样本时两者都是它。
pub fn percentile(sorted: &[i64], p: f64) -> Option<i64> {
    if sorted.is_empty() {
        return None;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    Some(sorted[idx.min(sorted.len() - 1)])
}

#[cfg(test)]
mod tests {
    use super::*;

    const END: Millis = 1_700_000_000_000;

    #[test]
    fn still_resting_stays_even_if_theme_is_ready() {
        let plan = TroughPlan::default();
        assert_eq!(decide(END - 1, END, None, &plan), OpenDecision::Stay);
        assert_eq!(
            decide(END - 1, END, Some(END - 500), &plan),
            OpenDecision::Stay,
            "就绪了也要把休息时间休够"
        );
    }

    #[test]
    fn ready_at_the_end_opens_immediately() {
        let plan = TroughPlan::default();
        assert_eq!(decide(END, END, Some(END - 100), &plan), OpenDecision::Open);
    }

    #[test]
    fn not_ready_extends_the_trough_instead_of_showing_a_blank_page() {
        let plan = TroughPlan::default();
        assert_eq!(decide(END, END, None, &plan), OpenDecision::Extend);
        assert_eq!(decide(END + 400, END, None, &plan), OpenDecision::Extend);
        // 延长期内主题就绪 → 立刻可以睁眼
        assert_eq!(
            decide(END + 400, END, Some(END + 350), &plan),
            OpenDecision::Open
        );
    }

    #[test]
    fn extension_is_bounded_then_degrades() {
        let plan = TroughPlan::default();
        assert_eq!(
            decide(END + 799, END, None, &plan),
            OpenDecision::Extend,
            "上限内继续黑"
        );
        assert_eq!(
            decide(END + 800, END, None, &plan),
            OpenDecision::Degrade,
            "到上限就降级，绝不无限等主题"
        );
    }

    #[test]
    fn zero_extension_degrades_at_the_boundary() {
        let plan = TroughPlan {
            max_extension_ms: 0,
        };
        assert_eq!(decide(END, END, None, &plan), OpenDecision::Degrade);
    }

    #[test]
    fn percentile_reports_distribution_not_a_point() {
        let mut v = vec![10, 20, 30, 40, 50, 60, 70, 80, 90, 100];
        v.sort_unstable();
        assert_eq!(percentile(&v, 0.5), Some(60)); // round(9*0.5)=5 → 60
        assert_eq!(percentile(&v, 0.95), Some(100)); // round(9*0.95)=9
        assert_eq!(percentile(&[], 0.5), None);
        assert_eq!(percentile(&[7], 0.95), Some(7));
    }
}
