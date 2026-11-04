//! S3 验收：调度 / 自适应 / 回放三件事必须能连起来自证。
//!
//! 口径（docs/explanation/design.md）：
//! ① 决策是纯函数（`due` 不改参数、同输入同输出）；
//! ② 优先级/冷却/推后/升级显式且有用例；
//! ③ 自适应只降不升、有界，且**能被回放检验**（跳过史 → 阈值变短 → 决策更早）。

use recoup_core::config::Config;
use recoup_core::event::{Event, EventKind, Outcome, Tier};
use recoup_core::policy::{adapt, AdaptPolicy};
use recoup_core::replay::{format_timeline, replay, ReplayOptions};
use recoup_core::schedule::{due, escalated_duration, InputSnapshot, SchedulePolicy, Trigger};
use recoup_core::{Balance, LedgerPolicy, Ratio, MIN};

const T0: i64 = 1_700_000_000_000;

fn work_from(t0: i64, secs: i64) -> Vec<Event> {
    vec![
        Event::new(
            t0,
            EventKind::WorkStarted {
                session_id: "s".into(),
            },
        ),
        Event::new(
            t0 + secs * 1000,
            EventKind::WorkEnded {
                session_id: "s".into(),
            },
        ),
    ]
}

fn skipped(at: i64) -> Event {
    Event::break_skipped_user(at, format!("b{at}"), Tier::Short, "开会").unwrap()
}

fn done(at: i64) -> Event {
    Event::new(
        at,
        EventKind::BreakSettled {
            break_id: format!("d{at}"),
            tier: Tier::Short,
            outcome: Outcome::Done,
            actual_s: 90,
            away_s: 90,
            idle_s: 0,
            confidence: recoup_core::Confidence::High,
        },
    )
}

/// ③ 自适应能被回放检验：同一段工作，跳过史越多，第一次提醒越早。
#[test]
fn skip_history_shortens_the_timeline() {
    let ledger = LedgerPolicy::default();
    let base_sched = SchedulePolicy::from_config(&Config::default());
    let ev = work_from(T0, 4 * 60 * 60);
    let opts = ReplayOptions {
        step_ms: 60_000,
        until_ms: T0 + 4 * 60 * MIN,
        natural_pause_after_ms: 60_000,
        assume: recoup_core::replay::Assume::Done,
    };
    let input = |t: i64, _b: &Balance| InputSnapshot::at(t);

    let baseline = replay(&ev, &ledger, &base_sched, &opts, input);
    assert!(!baseline.is_empty());
    let first_baseline = baseline[0].at_ms;

    // 昨天全在跳过：自适应把阈值压到下界。
    let history: Vec<Event> = (0..6)
        .map(|i| skipped(T0 - 24 * 60 * MIN + i * MIN))
        .collect();
    let a = adapt(&history, &AdaptPolicy::default(), T0);
    assert_eq!(a.scale, Ratio::new(1, 2), "六次全跳 → 贴下界");

    let mut sched = SchedulePolicy::from_config(&Config::default());
    sched.threshold_scale = a.scale;
    let shortened = replay(&ev, &ledger, &sched, &opts, input);
    assert!(!shortened.is_empty());
    assert!(
        shortened[0].at_ms < first_baseline,
        "跳过率高 → 提醒更早（{} vs {}）",
        shortened[0].at_ms,
        first_baseline
    );

    // 反向：状态良好时不会变早（只降不升）
    let good: Vec<Event> = (0..6).map(|i| done(T0 - 24 * 60 * MIN + i * MIN)).collect();
    let g = adapt(&good, &AdaptPolicy::default(), T0);
    assert_eq!(g.scale, Ratio::ONE);
    let mut sched2 = SchedulePolicy::from_config(&Config::default());
    sched2.threshold_scale = g.scale;
    let same = replay(&ev, &ledger, &sched2, &opts, |t, _b| InputSnapshot::at(t));
    assert_eq!(same[0].at_ms, first_baseline, "没跳过就不该提前");
}

/// ② 优先级 / 冷却 / 推后 / 升级在一条时间线里同时成立。
#[test]
fn priority_cooldown_postpone_and_escalation_are_visible_in_the_timeline() {
    let policy = SchedulePolicy::from_config(&Config::default());
    assert!(policy.cooldown_s > 0);
    let bal = Balance {
        unrested_s: 3 * 60 * 60,
        current_streak_s: 3 * 60 * 60,
        debt_s: 240,
        ..Balance::default()
    };
    let mut snap = InputSnapshot::at(T0);
    snap.natural_pause = true;

    // 三层同时满足 → 长层赢
    let d = due(&bal, &snap, &policy).expect("应该触发");
    assert_eq!(d.tier, Tier::Long, "long > short > micro");

    // 在休息里 → 不再触发
    snap.in_break = true;
    assert!(due(&bal, &snap, &policy).is_none());
    snap.in_break = false;

    // 冷却 → 不触发
    let mut cooled = bal;
    cooled.last_settled_at_ms = Some(T0 - 60_000);
    assert!(due(&cooled, &snap, &policy).is_none(), "刚结算完要等冷却");

    // 推后 → 不触发；连推超上限 → 强制
    snap.deferred_until_ms = Some(T0 + 5 * MIN);
    assert!(due(&bal, &snap, &policy).is_none());
    snap.now_ms = T0 + 6 * MIN;
    assert!(due(&bal, &snap, &policy).is_some(), "推后到期");
    snap.now_ms = T0;
    snap.postpone_used = policy.postpone_max;
    assert!(
        due(&bal, &snap, &policy).unwrap().postponed_override,
        "超过上限后推后失效"
    );
    snap.postpone_used = 0;
    snap.deferred_until_ms = None;

    // 升级加时：连续跳过 ≥ escalate_after 才生效，且封顶
    let mut streak = bal;
    streak.skip_streak = policy.escalate_after;
    let d = due(&streak, &snap, &policy).unwrap();
    assert_eq!(
        d.planned_s,
        d.escalated_from_s.unwrap() + policy.escalate_step_s
    );
    let (capped, _) = escalated_duration(&policy, 30, u32::MAX);
    assert_eq!(capped, 30 + policy.escalate_cap_s, "加时有上限");
}

/// ① 决策是纯函数：不接受任何隐藏状态，也不能改参数。
#[test]
fn due_is_pure_and_input_driven() {
    let policy = SchedulePolicy::from_config(&Config::default());
    let bal = Balance {
        unrested_s: 40 * 60,
        current_streak_s: 40 * 60,
        debt_s: 40,
        ..Balance::default()
    };
    let snap = InputSnapshot::at(T0);
    let a = due(&bal, &snap, &policy);
    let b = due(&bal, &snap, &policy);
    assert_eq!(a, b);
    assert_eq!(bal.unrested_s, 40 * 60, "due 不得修改入参");
    // 触发原因要能被周报分组
    assert!(matches!(
        a.unwrap().trigger,
        Trigger::Interval | Trigger::WorkContinuous | Trigger::Debt
    ));
}

/// 回放助手本身可用，且回放会模拟"这次休息被完成了"的后果。
#[test]
fn replay_timeline_is_printable_and_models_the_consequences() {
    let opts = ReplayOptions {
        step_ms: 60_000,
        until_ms: T0 + 5 * 60 * MIN,
        natural_pause_after_ms: 60_000,
        assume: recoup_core::replay::Assume::Done,
    };
    let ev = work_from(T0, 5 * 60 * 60);
    let input = |t: i64, _b: &Balance| InputSnapshot::at(t);

    // ① 默认三层：微休息照做 → 连续段被清 → 长休息不会"硬来"，时间线不刷屏
    let all = replay(
        &ev,
        &LedgerPolicy::default(),
        &SchedulePolicy::from_config(&Config::default()),
        &opts,
        input,
    );
    let text = format_timeline(&all);
    assert!(text.contains("micro"), "{text}");
    assert!(
        !text.contains("long"),
        "微休息照做时不该冒出长休息：\n{text}"
    );
    assert!(all.len() <= 12, "5 小时里微休息不该弹几十次：{}", all.len());
    assert!(text.starts_with('+'), "偏移从时间线起点算：{text}");
    assert!(all
        .windows(2)
        .all(|w| w[1].at_ms >= w[0].at_ms + w[0].planned_s * 1000));

    // ② 只有长层：连续 2 小时后出现长休息
    let mut long_only = SchedulePolicy::from_config(&Config::default());
    long_only.tiers.retain(|r| r.tier == Tier::Long);
    let points = replay(&ev, &LedgerPolicy::default(), &long_only, &opts, |t, _b| {
        InputSnapshot::at(t)
    });
    // 5 小时连续工作 → 两次长休息（2h 触发，休息 5 分钟后重新计 2h）
    assert_eq!(points.len(), 2, "{points:?}");
    assert!(points.iter().all(|p| p.tier == Tier::Long));
    assert_eq!(points[0].at_ms, T0 + 120 * MIN, "连续 2 小时整触发");
    assert_eq!(
        points[1].at_ms,
        T0 + (120 + 5 + 120) * MIN,
        "休息 5 分钟后重新累计 2 小时"
    );

    // 步长越细，决策时刻越靠前（不会因为采样粗而错过）
    let fine = ReplayOptions {
        step_ms: 10_000,
        ..opts
    };
    let fine_points = replay(&ev, &LedgerPolicy::default(), &long_only, &fine, |t, _b| {
        InputSnapshot::at(t)
    });
    assert_eq!(fine_points[0].at_ms, T0 + 120 * MIN);
}
