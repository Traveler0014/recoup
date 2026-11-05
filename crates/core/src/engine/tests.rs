//! 引擎单测：用假信号把「区间划分 / 会话边界 / 休息生命周期」钉死。
//!
//! 为什么用假信号而不是真机：这些是**判定逻辑**，错一次就会污染一个月的账。
//! 真机只负责验证"信号能不能取到"（那是 app 层 selftest 的事）。

use super::*;
use crate::clock::MIN as MINUTE;
use crate::config::Config;

/// 可编程的假信号源。
struct Fake {
    now: Millis,
    idle_s: i64,
    locked: bool,
    display_off: bool,
    fullscreen: bool,
    suppression: Option<&'static str>,
    last_input: Millis,
}

impl Fake {
    fn new(now: Millis) -> Self {
        Self {
            now,
            idle_s: 0,
            locked: false,
            display_off: false,
            fullscreen: false,
            suppression: None,
            last_input: now,
        }
    }

    fn advance(&mut self, ms: Millis) {
        self.now += ms;
        self.last_input = self.now;
        self.idle_s = 0;
    }

    /// 什么都不动地推进时间（用户没输入）。
    fn idle_for(&mut self, ms: Millis) {
        self.now += ms;
        self.idle_s += ms / 1000;
    }

    fn lock(&mut self) {
        self.locked = true;
        // 锁屏时最后输入时间不变，由测试自己控制 idle
    }
}

impl Signals for Fake {
    fn now_ms(&self) -> Millis {
        self.now
    }
    fn idle_s(&self) -> i64 {
        self.idle_s
    }
    fn session_locked(&self) -> bool {
        self.locked
    }
    fn display_off(&self) -> bool {
        self.display_off
    }
    fn fullscreen_video(&self) -> bool {
        self.fullscreen
    }
    fn last_input_at_ms(&self) -> Millis {
        self.last_input
    }
    fn suppression(&self) -> Option<&'static str> {
        self.suppression
    }
}

const T0: Millis = 1_700_000_000_000;

fn engine() -> Engine {
    let cfg = Config::default();
    Engine::new(&cfg, SchedulePolicy::from_config(&cfg))
}

fn quiet() -> Balance {
    Balance::default()
}

/// 让引擎"坐够了"：开场会有一个 `grace_after_session_start` 的免打扰窗口，
/// 所以先跑一次会话再越过它。
fn armed(fake: &mut Fake, bal: &Balance) -> Engine {
    let mut e = engine();
    e.tick(fake, bal);
    fake.advance(61 * 1000);
    // 停手 3 秒 = 自然停顿点：长层的 `natural_pause` 闸门才会放行
    fake.last_input = fake.now - 3_000;
    e.tick(fake, bal);
    e.drain();
    e
}

/// 让调度认为"现在该长休息"的账本快照。
fn overdue() -> Balance {
    Balance {
        unrested_s: 3 * 60 * 60,
        current_streak_s: 3 * 60 * 60,
        debt_s: 240,
        ..Balance::default()
    }
}

#[test]
fn session_opens_and_closes_on_gap() {
    let mut e = engine();
    let mut s = Fake::new(T0);
    let ev = e.tick(&s, &quiet());
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].kind.name(), "work_started");

    // 静默 20 分钟（< session_gap 30m）：会话还在
    s.idle_for(20 * MINUTE);
    let ev = e.tick(&s, &quiet());
    assert!(ev.is_empty(), "还没到会话边界");

    // 再静默 20 分钟（累计 40m ≥ 30m）：会话关闭
    s.idle_for(20 * MINUTE);
    let ev = e.tick(&s, &quiet());
    let names: Vec<&str> = ev.iter().map(|x| x.kind.name()).collect();
    assert_eq!(names, vec!["work_ended", "session_closed"]);
    match &ev[1].kind {
        EventKind::SessionClosed { after_idle_s, .. } => assert!(*after_idle_s >= 30 * 60),
        other => panic!("{other:?}"),
    }
}

#[test]
fn self_initiated_away_is_emitted_after_min() {
    let mut e = engine();
    let mut s = Fake::new(T0);
    e.tick(&s, &quiet());

    // 锁屏走开：窗口打开
    s.lock();
    s.idle_for(60 * 1000);
    e.tick(&s, &quiet());
    // 走开 40 分钟：这一段同时越过会话边界（30m）
    s.idle_for(40 * MINUTE);
    let ev = e.tick(&s, &quiet());
    let names: Vec<&str> = ev.iter().map(|x| x.kind.name()).collect();
    assert!(
        names.contains(&"session_closed"),
        "会话边界也要落：{names:?}"
    );
    assert!(
        !names.contains(&"away_observed"),
        "人还没回来，窗口先不闭合"
    );

    // 回来：窗口闭合 → 产出 AwayObserved
    s.locked = false;
    s.advance(60 * 1000);
    let ev = e.tick(&s, &quiet());
    let away = ev
        .iter()
        .find(|x| x.kind.name() == "away_observed")
        .expect("离席窗口应该闭合");
    match &away.kind {
        EventKind::AwayObserved {
            away_s,
            idle_s,
            confidence,
            source,
            strong,
            ..
        } => {
            assert!(*away_s >= 40 * 60, "离席秒数对了：{away_s}");
            assert_eq!(*idle_s, 0, "区间互斥：离席那段不再计入 idle");
            assert_eq!(*confidence, Confidence::High);
            assert_eq!(source, "session_locked");
            assert!(*strong, "锁屏是强证据");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn short_away_is_not_emitted() {
    let mut s = Fake::new(T0);
    let mut e = armed(&mut s, &quiet());
    s.lock();
    s.idle_for(30 * 1000);
    e.tick(&s, &quiet());
    s.locked = false;
    s.advance(1000);
    let ev = e.tick(&s, &quiet());
    assert!(
        !ev.iter().any(|x| x.kind.name() == "away_observed"),
        "1 分钟的自发离席不值得记一笔"
    );
}

#[test]
fn idle_in_a_rest_window_is_partitioned_from_away() {
    let mut s = Fake::new(T0);
    let bal = overdue();
    let mut e = armed(&mut s, &bal);
    // 起一次休息
    e.tick(&s, &bal);
    assert!(e.in_break(), "应该已经进入预告期");
    // 预告期
    s.advance(20 * 1000);
    e.tick(&s, &bal);
    // 过场（不计入休息）
    s.advance(1500);
    e.notify_enter_done(s.now);
    // 休息 90 秒：前 30 秒人走开（锁屏），后 60 秒只是手停了
    s.lock();
    s.idle_for(30 * 1000);
    e.tick(&s, &bal);
    // 人回来了，但手停着（idle 10s：够 break_idle 8s，不够离席 15s）
    s.locked = false;
    s.idle_s = 0;
    s.advance(30 * 1000);
    s.idle_s = 10;
    e.tick(&s, &bal);
    s.advance(30 * 1000);
    s.idle_s = 10;
    e.tick(&s, &bal);
    let ev = e.notify_and_drain(s.now);
    let settled = ev
        .iter()
        .find(|x| x.kind.name() == "break_settled")
        .expect("应该有结算事件");
    match &settled.kind {
        EventKind::BreakSettled {
            actual_s,
            away_s,
            idle_s,
            ..
        } => {
            assert!(*actual_s >= 85 && *actual_s <= 95, "actual≈90：{actual_s}");
            assert!(*away_s >= 29 && *away_s <= 31, "away≈30：{away_s}");
            assert!(*idle_s >= 55, "剩下的静止时间计 idle：{idle_s}");
            assert!(
                away_s + idle_s <= actual_s + 2,
                "两栏之和不能超过休息时长：{away_s}+{idle_s} vs {actual_s}"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn transitions_do_not_count_as_rest() {
    let mut s = Fake::new(T0);
    let bal = overdue();
    let mut e = armed(&mut s, &bal);
    e.tick(&s, &bal);
    s.advance(20 * 1000);
    e.tick(&s, &bal);
    // 在 Enter 阶段停 10 秒（过场）——这段时间不该进 rest_ms
    s.advance(10 * 1000);
    e.tick(&s, &bal);
    e.notify_enter_done(s.now);
    s.advance(5 * 1000);
    e.tick(&s, &bal);
    let (rest_ms, _, _) = e.running_evidence().unwrap();
    assert!(rest_ms <= 5 * 1000 + 1, "过场不计：rest_ms={rest_ms}");
}

#[test]
fn idle_at_desk_is_weak_evidence() {
    // 屏幕亮着但人没动：产出弱证据（strong = false），账本只还债不清连续段。
    let mut s = Fake::new(T0);
    let mut e = armed(&mut s, &quiet());
    e.tick(&s, &quiet());
    // 手停下来：窗口先打开（真实采样是 1~2 秒一次，不是 5 分钟后才发现）
    s.idle_for(20 * 1000);
    e.tick(&s, &quiet());
    // 继续静止 5 分钟（idle，不锁屏）
    s.idle_for(5 * 60 * 1000);
    e.tick(&s, &quiet());
    s.advance(1000);
    let ev = e.tick(&s, &quiet());
    let away = ev
        .iter()
        .find(|x| x.kind.name() == "away_observed")
        .expect("应该产出弱证据离席");
    match &away.kind {
        EventKind::AwayObserved { strong, idle_s, .. } => {
            assert!(!*strong, "屏幕亮着但空闲 = 弱证据");
            assert!(*idle_s >= 4 * 60, "静止秒数记在 idle 上：{idle_s}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn away_tier_pauses_while_the_user_is_at_the_keyboard() {
    // 长休息的义务是离席：人在打字时，计时必须停住。
    let mut s = Fake::new(T0);
    let bal = overdue();
    let mut e = armed(&mut s, &bal);
    e.tick(&s, &bal);
    s.advance(20 * 1000);
    e.tick(&s, &bal);
    s.advance(1500);
    e.notify_enter_done(s.now);

    // 人在打字（idle=0）
    s.advance(10 * 1000);
    e.tick(&s, &bal);
    let st = e.running_state().unwrap();
    assert!(st.paused, "长休息在键鼠前应该暂停");
    assert_eq!(st.pause_reason, Some("at_keyboard"));
    assert!(st.rest_ms <= 1000, "暂停期间不计入休息：{}", st.rest_ms);

    // 人走开
    s.lock();
    s.idle_for(20 * 1000);
    e.tick(&s, &bal);
    let st = e.running_state().unwrap();
    assert!(!st.paused);
    assert!(st.rest_ms >= 19 * 1000, "走开后恢复计时：{}", st.rest_ms);
    assert!(st.away_ms >= 19 * 1000);
}

#[test]
fn suppression_prevents_prompting_and_is_recorded() {
    let mut s = Fake::new(T0);
    let bal = overdue();
    // 用静默余额"武装"（不触发休息），再拿 overdue 让调度认为该弹
    let mut e = armed(&mut s, &quiet());
    s.suppression = Some("fullscreen");
    let ev = e.tick(&s, &bal);
    assert!(!e.in_break(), "全屏时不该弹提醒");
    assert!(
        ev.iter().any(|x| x.kind.name() == "break_suppressed"),
        "抑制必须留痕：{:?}",
        ev.iter().map(|x| x.kind.name()).collect::<Vec<_>>()
    );
    // 连续几秒的抑制只留一条痕
    s.advance(3000);
    let ev = e.tick(&s, &bal);
    assert!(
        !ev.iter().any(|x| x.kind.name() == "break_suppressed"),
        "只在进入抑制时记一次"
    );
    // 退出抑制后恢复
    s.suppression = None;
    s.advance(1000);
    e.tick(&s, &bal);
    assert!(e.suppression().is_none());
}

#[test]
fn suppression_is_not_away_evidence() {
    let mut s = Fake::new(T0);
    let mut e = armed(&mut s, &quiet());
    s.suppression = Some("fullscreen");
    s.idle_for(10 * 60 * 1000); // 看视频看了 10 分钟，一动不动
    let ev = e.tick(&s, &quiet());
    assert!(
        !ev.iter().any(|x| x.kind.name() == "away_observed"),
        "在看视频 ≠ 走开了：不该产出离席证据"
    );
    // 恢复后，同样长度的静止会被正常记成弱证据（窗口要先打开再累积）
    s.suppression = None;
    s.advance(1000);
    e.tick(&s, &quiet());
    s.idle_for(20 * 1000);
    e.tick(&s, &quiet());
    s.idle_for(10 * 60 * 1000);
    e.tick(&s, &quiet());
    s.advance(1000);
    let ev = e.tick(&s, &quiet());
    assert!(
        ev.iter().any(|x| x.kind.name() == "away_observed"),
        "恢复后正常记弱证据：{:?}",
        ev.iter().map(|x| x.kind.name()).collect::<Vec<_>>()
    );
}

#[test]
fn user_pause_suppresses_but_keeps_recording() {
    let mut s = Fake::new(T0);
    let bal = overdue();
    let mut e = armed(&mut s, &quiet());
    e.set_user_paused(true);
    let ev = e.tick(&s, &bal);
    assert!(!e.in_break(), "暂停期间不弹");
    assert!(ev.iter().any(|x| x.kind.name() == "break_suppressed"));
    assert_eq!(e.suppression(), Some("user_paused"));
    assert!(e.user_paused());
    // 暂停不阻止会话与工作时间继续被记录
    s.advance(5 * 60 * 1000);
    let ev = e.tick(&s, &bal);
    assert!(
        !ev.iter().any(|x| x.kind.name() == "session_closed"),
        "暂停不是会话结束"
    );
    e.set_user_paused(false);
    s.advance(1000);
    e.tick(&s, &bal);
    assert!(e.suppression().is_none());
}

#[test]
fn hold_end_before_min_is_a_system_skip_after_min_is_done() {
    // "我不想等" = 系统常量跳过；达标后长按 = 正常收尾。
    let mut s = Fake::new(T0);
    let bal = overdue();
    let mut e = armed(&mut s, &bal);
    e.tick(&s, &bal);
    s.advance(20 * 1000);
    e.tick(&s, &bal);
    s.advance(1500);
    e.notify_enter_done(s.now);
    // 刚进休息（< min_duration）就长按 → HoldEnd 跳过
    s.advance(2000);
    e.tick(&s, &bal);
    e.intent_hold_end(s.now);
    let ev = e.drain();
    let skip = ev
        .iter()
        .find(|x| x.kind.name() == "break_skipped")
        .expect("应该记成跳过");
    match &skip.kind {
        EventKind::BreakSkipped { reason, .. } => {
            assert_eq!(reason.source(), "hold_end");
            assert_eq!(reason.id(), crate::event::REASON_HOLD_END);
        }
        other => panic!("{other:?}"),
    }
    assert!(!e.in_break(), "长按之后不再处于休息中");
}

#[test]
fn skip_requires_a_reason_and_emergency_has_its_own() {
    let mut s = Fake::new(T0);
    let bal = overdue();
    let mut e = armed(&mut s, &bal);
    e.tick(&s, &bal);
    assert!(e.in_break(), "应该已经起了一次休息");
    assert!(e.intent_skip(s.now, "   ").is_err(), "空理由必须被拒");
    e.intent_skip(s.now, "开会").unwrap();
    let ev = e.drain();
    match &ev[0].kind {
        EventKind::BreakSkipped { reason, .. } => assert_eq!(reason.id(), "开会"),
        other => panic!("{other:?}"),
    }

    // 应急：固定常量（先等过结算冷却，再起一次）
    s.advance(6 * 60 * 1000);
    s.last_input = s.now - 3_000; // 手停着：长层的自然停顿闸门才放行
    e.tick(&s, &bal);
    assert!(e.in_break(), "冷却过后应该再起一次：{:?}", e.phase());
    e.intent_emergency(s.now);
    let ev = e.drain();
    match &ev[0].kind {
        EventKind::BreakSkipped { reason, .. } => {
            assert_eq!(reason.id(), crate::event::REASON_EMERGENCY)
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn postpone_is_capped() {
    let mut s = Fake::new(T0);
    let bal = overdue();
    let mut e = armed(&mut s, &bal);
    let cfg = Config::default();
    for i in 0..cfg.interaction.postpone_max {
        // 推后到期前不会重新触发
        s.advance(cfg.interaction.postpone_duration_ms + 1000);
        e.tick(&s, &bal);
        assert!(e.intent_postpone(s.now), "第 {i} 次推后应该被接受");
        let ev = e.drain();
        assert!(ev.iter().any(|x| x.kind.name() == "break_postponed"));
    }
    e.tick(&s, &bal);
    assert!(!e.intent_postpone(s.now), "超过上限后不再接受推后");
}

impl Engine {
    /// 测试辅助：结算并取走事件。
    fn notify_and_drain(&mut self, now: Millis) -> Vec<Event> {
        self.notify_exit_done(now);
        self.drain()
    }
}

#[test]
fn idle_only_rest_is_medium_confidence_and_has_no_away() {
    // 短休息，人没锁屏、只是手停了：证据是 idle，不是 away。
    let mut s = Fake::new(T0);
    let bal = Balance {
        unrested_s: 50 * 60,
        current_streak_s: 50 * 60,
        ..Balance::default()
    };
    let mut e = armed(&mut s, &bal);
    let _ = e.tick(&s, &bal);
    s.advance(20 * 1000);
    let _ = e.tick(&s, &bal);
    s.advance(1_000);
    e.notify_enter_done(s.now);
    for _ in 0..18 {
        s.idle_for(5_000);
        let _ = e.tick(&s, &bal);
    }
    let ev = e.notify_and_drain(s.now);
    let settled = ev
        .iter()
        .find(|x| x.kind.name() == "break_settled")
        .expect("应该有结算事件");
    match &settled.kind {
        EventKind::BreakSettled {
            away_s,
            idle_s,
            confidence,
            ..
        } => {
            assert_eq!(*away_s, 0, "没有强证据就一秒 away 都不能记");
            assert!(*idle_s >= 80, "静止时间记在 idle：{idle_s}");
            assert_eq!(*confidence, Confidence::Medium, "纯 idle 是 medium");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn shutdown_settles_the_running_break_and_closes_the_session() {
    let mut s = Fake::new(T0);
    let bal = Balance {
        unrested_s: 50 * 60,
        current_streak_s: 50 * 60,
        ..Balance::default()
    };
    let mut e = armed(&mut s, &bal);
    let _ = e.tick(&s, &bal);
    s.advance(20 * 1000);
    let _ = e.tick(&s, &bal);
    s.advance(1_000);
    e.notify_enter_done(s.now);
    s.advance(5_000);
    let _ = e.tick(&s, &bal);

    e.shutdown(s.now);
    let ev = e.drain();
    assert!(
        ev.iter().any(|x| x.kind.name() == "break_settled"),
        "退出时进行中的休息必须结算"
    );
    assert!(
        ev.iter().any(|x| x.kind.name() == "session_closed"),
        "退出时必须关闭会话"
    );
    assert_eq!(e.phase(), Phase::Idle);
}

#[test]
fn a_settle_is_followed_by_a_cooldown_not_another_break() {
    // 现场：每次休息结算后 1 秒又排下一次，五分钟内连环弹了 6 次。
    // 原因是调用方给的账本快照还是结算之前的（`last_settled_at_ms` 还没刷新），
    // 冷却只靠账本挡不住——引擎必须自己记一笔。
    let mut s = Fake::new(T0);
    let bal = overdue();
    let mut e = armed(&mut s, &bal);
    e.tick(&s, &bal);
    s.advance(20 * 1000);
    e.tick(&s, &bal);
    s.advance(1_000);
    e.notify_enter_done(s.now);
    s.lock();
    s.idle_for(6 * 60 * 1000);
    e.tick(&s, &bal);
    s.locked = false;
    e.notify_exit_done(s.now);
    e.drain();

    // 结算之后立刻再 tick：旧余额仍然说"该弹了"，但不许弹。
    s.advance(1_000);
    let ev = e.tick(&s, &bal);
    assert!(
        !ev.iter().any(|x| x.kind.name() == "break_scheduled"),
        "结算后不该立刻再排一次：{:?}",
        ev.iter().map(|x| x.kind.name()).collect::<Vec<_>>()
    );

    // 冷却过后（5 分钟）才允许再弹。
    s.advance(6 * 60 * 1000);
    s.last_input = s.now - 3_000;
    let ev = e.tick(&s, &bal);
    assert!(
        ev.iter().any(|x| x.kind.name() == "break_scheduled"),
        "冷却过后应该恢复：{:?}",
        ev.iter().map(|x| x.kind.name()).collect::<Vec<_>>()
    );
}

#[test]
fn blocking_tiers_pause_while_the_user_is_at_the_keyboard() {
    // 短休息是遮挡层：人在打字时，计时必须停住（否则 HUD 上"已获得休息"
    // 会一路走到 90 秒，而信用是 0——用户看到的就是"计时很混乱"）。
    let mut s = Fake::new(T0);
    // 50 分钟连续在工位：短休息（遮挡 + 长按结束）被排上。
    let bal = Balance {
        unrested_s: 50 * 60,
        current_streak_s: 50 * 60,
        ..Balance::default()
    };
    let mut e = armed(&mut s, &bal);
    let _ = e.tick(&s, &bal);
    s.advance(20 * 1000);
    e.tick(&s, &bal);
    s.advance(1_000);
    e.notify_enter_done(s.now);
    assert_eq!(e.running_state().unwrap().tier, Tier::Short, "应该是短休息");

    // 打字 10 秒：暂停，一秒都不计入。
    s.advance(10 * 1000);
    e.tick(&s, &bal);
    let st = e.running_state().unwrap();
    assert!(st.paused, "遮挡层在键鼠前应暂停");
    assert_eq!(st.pause_reason, Some("at_keyboard"));
    assert!(st.rest_ms <= 1_000, "暂停期间不计入：{}", st.rest_ms);

    // 手停下来（idle ≥ break_idle_threshold）：恢复计时。
    s.idle_for(10 * 1000);
    e.tick(&s, &bal);
    let st = e.running_state().unwrap();
    assert!(!st.paused, "手停下来就恢复");
    assert!(st.rest_ms >= 9 * 1000, "恢复后计入：{}", st.rest_ms);
}

#[test]
fn a_blocking_break_that_never_gets_evidence_gives_up() {
    // 人一直在打字：遮罩不能永远挂着（否则会话与离席证据全被挡住）。
    // 在键鼠前耗掉一整个计划时长后按 partial 收工。
    let mut s = Fake::new(T0);
    let bal = Balance {
        unrested_s: 50 * 60,
        current_streak_s: 50 * 60,
        ..Balance::default()
    };
    let mut e = armed(&mut s, &bal);
    let _ = e.tick(&s, &bal);
    s.advance(20 * 1000);
    e.tick(&s, &bal);
    s.advance(1_000);
    e.notify_enter_done(s.now);
    assert_eq!(e.running_state().unwrap().tier, Tier::Short, "应该是短休息");

    for _ in 0..8 {
        s.advance(15 * 1000);
        e.tick(&s, &bal);
    }
    assert_eq!(
        e.phase(),
        Phase::Exit,
        "打字耗满计划时长后应该收工，而不是一直挂着"
    );
    let st = e.running_state().unwrap();
    assert_eq!(st.rest_ms, 0, "没有证据就不该有休息时长");
}
