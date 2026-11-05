//! `recoup run`：无窗口地把采集层跑起来。
//!
//! 职责：真实信号 → `core::engine` → 事件落 SQLite。S4 采集层的实机验证手段：
//! 在真正的机器上跑一天，看 `away_observed` / `session_closed` / `break_settled`
//! 是不是符合直觉，再决定窗口与托盘怎么接。
//!
//! 关键决策与为什么：
//! - **没有 UI 也要把事件写全**：账本的正确性与窗口无关；先把数据采对，
//!   窗口只是"呈现"。这也是 core / app 拆分的直接好处。
//! - 余额每 5 秒重算一次而不是每 tick：`reduce` 是 O(事件数)，一天几百条无所谓，
//!   但没必要每秒都算。
//!
//! 契约：append-only 写库，Ctrl+C 直接退出（不会写坏事件流）。

use std::time::Duration;

use crate::config_path;
use crate::{expand_home, signals::WinSignals};
use recoup_core::config;
use recoup_core::engine::{Engine, Phase};
use recoup_core::schedule::SchedulePolicy;
use recoup_core::{Clock, Store, SystemClock};

pub fn run(args: &[String]) -> i32 {
    let path = config_path(args);
    let loaded = config::load_file(&path);
    if loaded.has_errors() {
        eprintln!("配置有错误，先修：");
        eprintln!("{}", loaded.render_diagnostics());
        return 2;
    }
    let mut cfg = loaded.config.clone();
    let mut policy = cfg.ledger;

    let dir = expand_home(&cfg.general.data_dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("建目录失败 {}: {e}", dir.display());
        return 2;
    }
    let mut store = match Store::open(dir.join("recoup.sqlite")) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("打开数据库失败: {e}");
            return 2;
        }
    };

    // 上一次进程没正常退出时，把半截会话/休息收尾；否则账本会把关机的那段
    // 时间整段记成工作（现场出现过 1315 小时）。
    if let Ok(events) = store.events() {
        for ev in recoup_core::recover::close_dangling(&events) {
            if let Err(e) = store.append(&ev, &policy) {
                eprintln!("补写收尾事件失败: {e}");
            }
        }
    }

    let mut sched = SchedulePolicy::from_config(&cfg);
    let mut engine = Engine::new(&cfg, sched.clone());
    engine.set_run_token(SystemClock.now_ms());
    let mut effective = loaded.effective.clone();
    let sig = WinSignals::new();
    let clock = SystemClock;
    let mut balance = store.balance(&policy, &clock).unwrap_or_default();
    println!(
        "recoup run 已启动（无窗口）。config={} db={}",
        loaded.origin,
        dir.join("recoup.sqlite").display()
    );
    println!("按 Ctrl+C 结束。");

    let mut tick: u64 = 0;
    let mut cfg_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    loop {
        if tick % 5 == 0 {
            balance = store.balance(&policy, &clock).unwrap_or(balance);
        }
        if tick % 300 == 0 && cfg.policy.adapt {
            if let Ok(events) = store.events() {
                let r = recoup_core::policy::adapt(
                    &events,
                    &recoup_core::policy::AdaptPolicy::default(),
                    SystemClock.now_ms(),
                );
                sched.threshold_scale = r.scale;
                engine.set_schedule(sched.clone());
            }
        }
        if tick % 20 == 0 {
            let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            if mtime != cfg_mtime {
                cfg_mtime = mtime;
                let loaded = config::load_file(&path);
                if loaded.has_errors() {
                    eprintln!("配置有错误，保留旧值");
                } else {
                    let changes: Vec<recoup_core::event::ConfigChange> = loaded
                        .effective
                        .iter()
                        .filter_map(|(k, new)| {
                            let old = effective.get(k)?;
                            (old.value != new.value).then(|| recoup_core::event::ConfigChange {
                                key: k.clone(),
                                old_value: old.value.to_toml(),
                                new_value: new.value.to_toml(),
                            })
                        })
                        .collect();
                    effective = loaded.effective.clone();
                    if !changes.is_empty() {
                        let ev = recoup_core::Event::new(
                            SystemClock.now_ms(),
                            recoup_core::EventKind::ConfigReloaded { changes },
                        );
                        let _ = store.append(&ev, &policy);
                    }
                    cfg = loaded.config.clone();
                    policy = cfg.ledger;
                    engine.apply_config(&cfg);
                    sched = SchedulePolicy::from_config(&cfg);
                    engine.set_schedule(sched.clone());
                }
            }
        }

        let mut events = engine.tick(&sig, &balance);
        // 无窗口模式没有过场：进入/退出阶段立即完成，否则引擎会停在 Enter。
        let now = SystemClock.now_ms();
        match engine.phase() {
            Phase::Enter => {
                engine.notify_enter_done(now);
                events.extend(engine.drain());
            }
            Phase::Exit => {
                engine.notify_exit_done(now);
                events.extend(engine.drain());
            }
            _ => {}
        }
        for e in &events {
            if let Err(err) = store.append(e, &policy) {
                eprintln!("写事件失败: {err}");
            }
            println!(
                "  [{}] {}  debt={}s unrested={}s",
                fmt_time(e.at_ms),
                e.kind.name(),
                balance.debt_s,
                balance.unrested_s
            );
        }
        if let Some(st) = engine.running_state() {
            if tick % 10 == 0 {
                println!(
                    "  · 休息中 {:?} rest={}s away={}s idle={}s{}",
                    st.tier,
                    st.rest_ms / 1000,
                    st.away_ms / 1000,
                    st.idle_ms / 1000,
                    if st.paused {
                        "（已暂停：人在键鼠前）"
                    } else {
                        ""
                    }
                );
            }
        }
        std::thread::sleep(Duration::from_secs(1));
        tick += 1;
    }
}

fn fmt_time(ms: i64) -> String {
    let s = (ms / 1000) % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}
