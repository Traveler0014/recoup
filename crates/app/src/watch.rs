//! `recoup watch`：信号实时流。**一行一个变化，带时间戳**。
//!
//! 职责：让"这台机器上的信号到底通不通"变成可以当场验证的事实。
//!
//! 为什么必须有它：锁屏链路只能由用户自己按一次 Win+L 来验（我不该动别人的会话）。
//! 有了 `watch`，用户按一次 Win+L，屏幕上就应该出现 `lock on` / `lock off` 两行——
//! 这就是那条证据。同理可以验显示器熄灭、全屏抑制、离席窗口的强/弱标记。
//!
//! 契约：只在**状态变化**时打印（不刷屏）；时间戳是本地时间；
//! 事件的打印不落库（`watch` 只看不记）。

use std::time::Duration;

use crate::config_path;
use crate::signals::WinSignals;
use recoup_core::config;
use recoup_core::engine::{Engine, Signals};
use recoup_core::schedule::SchedulePolicy;

/// 空闲秒数的"档位"：只在跨档时打印，避免每 500ms 一行。
fn idle_bucket(s: i64) -> &'static str {
    match s {
        0..=2 => "0-2s",
        3..=9 => "3-9s",
        10..=14 => "10-14s",
        15..=29 => "15-29s(离席线)",
        30..=59 => "30-59s",
        60..=299 => "1-5m",
        300..=1799 => "5-30m",
        _ => ">30m",
    }
}

struct Snap {
    idle_bucket: &'static str,
    locked: bool,
    display: &'static str,
    suppression: Option<&'static str>,
}

pub fn run(args: &[String]) {
    let path = config_path(args);
    let loaded = config::load_file(&path);
    let cfg = loaded.config.clone();
    let sched = SchedulePolicy::from_config(&cfg);
    let mut engine = Engine::new(&cfg, sched);
    let sig = WinSignals::new();
    let balance = recoup_core::Balance::default();

    println!("recoup watch —— 只在状态变化时打印。按 Ctrl+C 结束。");
    println!("  验锁屏：按一次 Win+L，应该看到 `lock on` 与 `lock off` 两行");
    println!("  验熄屏：让显示器自动熄灭，应该看到 `display on→off`（或 dimmed）");
    println!("  验抑制：全屏播一个视频，应该看到 `suppression enter(fullscreen)`");
    println!();

    let mut prev = Snap {
        idle_bucket: idle_bucket(sig.idle_s()),
        locked: sig.session_locked(),
        display: crate::power::state_name(),
        suppression: engine.suppression(),
    };
    println!(
        "{} 初始  idle={} lock={} display={} suppression={}",
        stamp(),
        prev.idle_bucket,
        on_off(prev.locked),
        prev.display,
        prev.suppression.unwrap_or("none")
    );

    loop {
        let bucket = idle_bucket(sig.idle_s());
        if bucket != prev.idle_bucket {
            println!(
                "{} idle {} → {}（{}s）",
                stamp(),
                prev.idle_bucket,
                bucket,
                sig.idle_s()
            );
            prev.idle_bucket = bucket;
        }
        let locked = sig.session_locked();
        if locked != prev.locked {
            println!("{} lock {}", stamp(), on_off(locked));
            prev.locked = locked;
        }
        let display = crate::power::state_name();
        if display != prev.display {
            println!("{} display {} → {}", stamp(), prev.display, display);
            prev.display = display;
        }

        let events = engine.tick(&sig, &balance);
        for e in &events {
            println!("{} event {}", stamp(), describe(&e.kind));
        }
        let sup = engine.suppression();
        if sup != prev.suppression {
            match sup {
                Some(r) => println!("{} suppression enter({r})", stamp()),
                None => println!("{} suppression exit", stamp()),
            }
            prev.suppression = sup;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn describe(kind: &recoup_core::EventKind) -> String {
    use recoup_core::EventKind as K;
    match kind {
        K::WorkStarted { .. } => "work_started（会话开始）".into(),
        K::WorkEnded { .. } => "work_ended".into(),
        K::SessionClosed { after_idle_s, .. } => {
            format!("session_closed（空闲 {after_idle_s}s → 会话结束）")
        }
        K::AwayObserved {
            away_s,
            idle_s,
            strong,
            source,
            ..
        } => format!(
            "away_observed（{}；away={}s idle={}s source={}）",
            if *strong { "强证据" } else { "弱证据" },
            away_s,
            idle_s,
            source
        ),
        K::BreakSuppressed { reason } => format!("break_suppressed（{reason}）"),
        K::BreakScheduled {
            tier, planned_s, ..
        } => {
            format!("break_scheduled（{} {planned_s}s）", tier.as_str())
        }
        K::BreakRestStarted { tier, .. } => format!("break_rest_started（{}）", tier.as_str()),
        K::BreakRestEnded { .. } => "break_rest_ended".into(),
        K::BreakSettled {
            outcome,
            actual_s,
            away_s,
            idle_s,
            ..
        } => {
            format!("break_settled（{outcome:?} actual={actual_s}s away={away_s}s idle={idle_s}s）")
        }
        K::BreakSkipped { reason, .. } => format!("break_skipped（{}）", reason.id()),
        K::BreakPostponed { seconds, .. } => format!("break_postponed（{seconds}s）"),
        K::Rating { .. } => "rating".into(),
        K::Hydration { ml } => format!("hydration（{ml}ml）"),
        K::ThemeTimeout { theme, .. } => format!("theme_timeout（{theme}）"),
        K::ConfigReloaded { changes } => format!("config_reloaded（{} 个键）", changes.len()),
    }
}

fn on_off(v: bool) -> &'static str {
    if v {
        "on"
    } else {
        "off"
    }
}

fn stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let s = (now % 86_400) as i64;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}
