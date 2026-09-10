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
use recoup_core::engine::Engine;
use recoup_core::schedule::SchedulePolicy;
use recoup_core::{Store, SystemClock};

pub fn run(args: &[String]) {
    let path = config_path(args);
    let loaded = config::load_file(&path);
    if loaded.has_errors() {
        eprintln!("配置有错误，先修：");
        eprintln!("{}", loaded.render_diagnostics());
        return;
    }
    let cfg = loaded.config.clone();
    let policy = cfg.ledger;

    let dir = expand_home(&cfg.general.data_dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("建目录失败 {}: {e}", dir.display());
        return;
    }
    let mut store = match Store::open(dir.join("recoup.sqlite")) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("打开数据库失败: {e}");
            return;
        }
    };

    let sched = SchedulePolicy::from_config(&cfg);
    let mut engine = Engine::new(&cfg, sched);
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
    loop {
        if tick % 5 == 0 {
            balance = store.balance(&policy, &clock).unwrap_or(balance);
        }
        let events = engine.tick(&sig, &balance);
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
