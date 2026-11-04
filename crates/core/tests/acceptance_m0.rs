//! M0 验收的可执行版本。
//!
//! 为什么单独放一个集成测试：A1/A2/A3 是**行为口径**，不是实现细节。
//! 它们必须能被一行 `cargo test` 复核，而不是靠读代码相信。
//! 口径见 docs/explanation/break-lifecycle.md 与 docs/explanation/decisions.md。
//!
//! 这里只用 `recoup-core` 的公开 API——如果哪天有人把不变量挪进私有路径，
//! 这些测试会先碎。

use recoup_core::{
    reduce, Balance, Clock, Confidence, Event, EventKind, LedgerPolicy, Outcome, Ratio, SkipReason,
    Store, Tier, VirtualClock, MIN, SEC,
};

const T0: i64 = 1_700_000_000_000;

fn policy() -> LedgerPolicy {
    LedgerPolicy::default()
}

fn work(from: i64, secs: i64) -> [Event; 2] {
    [
        Event::new(
            from,
            EventKind::WorkStarted {
                session_id: "s1".into(),
            },
        ),
        Event::new(
            from + secs * SEC,
            EventKind::WorkEnded {
                session_id: "s1".into(),
            },
        ),
    ]
}

fn long_break_settle(at: i64, away_s: i64, confidence: Confidence) -> Event {
    Event::new(
        at,
        EventKind::BreakSettled {
            break_id: "b-long".into(),
            tier: Tier::Long,
            outcome: Outcome::Done,
            actual_s: away_s,
            away_s,
            idle_s: 0,
            confidence,
        },
    )
}

/// 一次微休息的结算：`idle_s` 是弱证据（在工位发呆/看视频），`away_s` 是强证据。
fn micro_settle(at: i64, away_s: i64, idle_s: i64) -> Event {
    Event::new(
        at,
        EventKind::BreakSettled {
            break_id: "b-micro".into(),
            tier: Tier::Micro,
            outcome: Outcome::Done,
            actual_s: 30,
            away_s,
            idle_s,
            confidence: Confidence::High,
        },
    )
}

/// A1：债只在 `credited_s > 0` 的休息后减少。
#[test]
fn a1_debt_only_clears_on_verified_rest() {
    let p = policy();
    let mut ev = work(T0, 60 * 60).to_vec();
    let clock = VirtualClock::new(T0 + 60 * MIN);

    let before = reduce(&ev, &p, &clock);
    assert_eq!(before.debt_s, 60, "工作 60 分钟 → 60 秒债（1/60）");
    assert_eq!(before.credited_s, 0);

    // 一次真正的长休息：离席 300 秒、高置信度。
    ev.push(long_break_settle(T0 + 60 * MIN, 300, Confidence::High));
    let after = reduce(&ev, &p, &clock);
    assert_eq!(after.debt_s, 0, "被验证的休息才让债下降");
    assert_eq!(after.credited_s, 300);
    assert_eq!(after.taken, 1);
}

/// A1 的反面：零信用的"完成"（人在打字穿过微休息层）不清债，也不清 `unrested_s`。
#[test]
fn a1b_zero_credit_completion_does_not_clear_debt() {
    let p = policy();
    let clock = VirtualClock::new(T0 + 60 * MIN);
    let mut ev = work(T0, 60 * 60).to_vec();
    ev.push(micro_settle(T0 + 60 * MIN, 0, 0)); // 覆盖层挂着，人一直在打字
    let bal = reduce(&ev, &p, &clock);
    assert_eq!(bal.credited_s, 0, "没有证据就没有信用");
    assert_eq!(bal.debt_s, 60, "债一分没清");
    assert_eq!(bal.taken, 1, "流程确实走完了，但账不认");
    assert_eq!(bal.unrested_s, 60 * 60, "连续未有效休息继续累积");
    assert!(bal.last_effective_rest_at_ms.is_none());

    // 同一个休息如果是"靠着不动"（idle ≥ 阈值）：拿部分信用，债开始下降。
    let mut ev2 = work(T0, 60 * 60).to_vec();
    ev2.push(micro_settle(T0 + 60 * MIN, 0, 30));
    let bal2 = reduce(&ev2, &p, &clock);
    assert_eq!(bal2.credited_s, 15, "idle 30 × 1/2");
    assert_eq!(bal2.debt_s, 45);
}

/// A2：关掉 UI ≠ 义务解除。三种"关掉"都不清债。
#[test]
fn a2_closing_ui_never_clears_debt() {
    let p = policy();
    let clock = VirtualClock::new(T0 + 60 * MIN);

    // (a) 人选的跳过：有事件、有理由，但债一点不动。
    let mut skip = work(T0, 60 * 60).to_vec();
    skip.push(Event::break_skipped_user(T0 + 60 * MIN, "b1", Tier::Short, "开会").unwrap());
    let a = reduce(&skip, &p, &clock);
    assert_eq!(a.debt_s, 60);
    assert_eq!(a.skipped, 1);
    assert_eq!(a.credited_s, 0);

    // (b) 进程被任务管理器杀掉：连事件都没有（休息期开始后没有 settle）。
    let mut killed = work(T0, 60 * 60).to_vec();
    killed.push(Event::new(
        T0 + 60 * MIN,
        EventKind::BreakRestStarted {
            break_id: "b1".into(),
            tier: Tier::Long,
            planned_s: 300,
            min_s: 60,
        },
    ));
    let b = reduce(&killed, &p, &clock);
    assert_eq!(b.debt_s, 60, "没有结算事件 = 债原封不动");
    assert_eq!(b.credited_s, 0);

    // (c) 应急出口：走的是固定常量理由，不是"无理由"，但同样不清债。
    let mut emergency = work(T0, 60 * 60).to_vec();
    emergency.push(Event::break_skipped_system(
        T0 + 60 * MIN,
        "b1",
        Tier::Long,
        SkipReason::Emergency,
    ));
    let c = reduce(&emergency, &p, &clock);
    assert_eq!(c.debt_s, 60);
    assert_eq!(c.skipped, 1);
}

/// A3（修订口径）：用户可见入口必须选理由；系统路径有固定常量；库里 NOT NULL。
#[test]
fn a3_skip_always_carries_a_reason_and_system_paths_are_labelled() {
    // 1) 空理由在构造期就被拒。
    assert!(Event::break_skipped_user(T0, "b1", Tier::Short, "   ").is_err());

    // 2) 数据库层也拦（第二道防线）。
    let p = policy();
    let mut s = Store::in_memory().unwrap();
    s.append(
        &Event::break_skipped_user(T0, "b1", Tier::Short, "正想到关键处").unwrap(),
        &p,
    )
    .unwrap();
    s.append(
        &Event::break_skipped_system(T0 + SEC, "b2", Tier::Long, SkipReason::Forced),
        &p,
    )
    .unwrap();
    let rows = s.skip_rows().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].1, "正想到关键处");
    assert_eq!(rows[0].2, "user");
    assert_eq!(
        rows[1].1, "forced",
        "系统路径记固定常量，不伪装成人选的理由"
    );
    assert_eq!(rows[1].2, "forced");
}

/// 本轮 schema 变更：离席只降置信度、不否决；在工位看视频拿部分信用。
#[test]
fn away_credit_is_discounted_not_vetoed() {
    let p = policy();
    let clock = VirtualClock::new(T0 + 60 * MIN);
    let high = vec![
        work(T0, 60 * 60)[0].clone(),
        long_break_settle(T0 + 60 * MIN, 300, Confidence::High),
    ];
    let medium = vec![
        work(T0, 60 * 60)[0].clone(),
        long_break_settle(T0 + 60 * MIN, 300, Confidence::Medium),
    ];
    assert_eq!(reduce(&high, &p, &clock).credited_s, 300);
    assert_eq!(
        reduce(&medium, &p, &clock).credited_s,
        150,
        "medium 只降不否决：300 × 1/2"
    );
}

/// 事件流为主：换策略后能重算历史投影。
#[test]
fn policy_change_recomputes_history_from_events() {
    let mut s = Store::in_memory().unwrap();
    let p = policy();
    s.append(&work(T0, 60 * 60)[0], &p).unwrap();
    s.append(&long_break_settle(T0 + 60 * MIN, 300, Confidence::High), &p)
        .unwrap();
    assert_eq!(s.break_row("b-long").unwrap().unwrap().1, Some(300));

    // 新规矩：高置信度也只认 1/3。
    let strict = LedgerPolicy {
        repay_high: Ratio::new(1, 3),
        ..policy()
    };
    s.rebuild_derived(&strict).unwrap();
    assert_eq!(
        s.break_row("b-long").unwrap().unwrap().1,
        Some(100),
        "派生表是\"当前规矩下的投影\"，事实（away_s=300）没有变"
    );
    assert_eq!(s.event_count().unwrap(), 2, "重算不动事件流");

    // 债曲线也随之改变（同一批事件、不同策略）。
    let clock = VirtualClock::new(T0 + 61 * MIN);
    let bal: Balance = s.balance(&strict, &clock).unwrap();
    assert_eq!(bal.credited_s, 100);
}

/// 过场不计入休息时长：休息计时与证据窗口都只覆盖 rest 稳态那一段。
#[test]
fn transition_time_is_not_rest_time() {
    let p = policy();
    // 闭眼过场 0.8s + 休息 90s + 睁眼 0.9s。证据窗口只有中间那 90 秒：
    // 如果过场漏进来，credited_s 会变成 92 而不是 90。
    let events = vec![
        Event::new(
            T0,
            EventKind::BreakRestStarted {
                break_id: "b".into(),
                tier: Tier::Short,
                planned_s: 90,
                min_s: 40,
            },
        ),
        Event::new(
            T0 + 90 * SEC,
            EventKind::BreakRestEnded {
                break_id: "b".into(),
            },
        ),
        Event::new(
            T0 + 92 * SEC,
            EventKind::BreakSettled {
                break_id: "b".into(),
                tier: Tier::Short,
                outcome: Outcome::Done,
                actual_s: 90,
                away_s: 90,
                idle_s: 0,
                confidence: Confidence::High,
            },
        ),
    ];
    let clock: &dyn Clock = &VirtualClock::new(T0 + 92 * SEC);
    let bal = reduce(&events, &p, clock);
    assert_eq!(bal.credited_s, 90, "过场那 2 秒不算休息");
    assert_eq!(bal.unrested_s, 0, "90 秒信用 ≥ min_credit 20 → 有效休息");
}
