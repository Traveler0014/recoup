//! `recoup` CLI：selftest / config / replay / run。
//!
//! 职责：把 core 的能力接成一条命令行。窗口与托盘（Tauri shell）接在同一层。
//!
//! 关键决策与为什么：
//! - **先有 CLI 再有 GUI**：`selftest` 与 `replay` 是"这台机器上到底哪些信号可用"
//!   与"改个参数这一天会怎么弹"的**事实来源**，它们不需要窗口，先做出来能立刻用。
//! - `config check` 的退出码：0 正常 / 1 `--strict` 下有 warning / 2 有 error，
//!   方便以后进 CI。
//!
//! 契约：本 binary 不联网；`run` 只写本地 SQLite（append-only 事件流）。

#[cfg(windows)]
mod control;
#[cfg(windows)]
mod keys;
mod power;
mod run;
mod selftest;
#[cfg(windows)]
mod shell;
mod signals;
mod watch;

use std::path::{Path, PathBuf};

use recoup_core::config::{self, Severity};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // 显示器电源只有通知、没有轮询：把通知线程起起来（幂等）。
    power::spawn();
    let code = match args.first().map(String::as_str) {
        Some("selftest") => {
            selftest::run(&args[1..]);
            0
        }
        Some("config") => config_cmd(&args[1..]),
        #[cfg(windows)]
        Some("preview") => {
            let kind = args
                .iter()
                .position(|a| a == "--preview")
                .and_then(|i| args.get(i + 1))
                .cloned()
                .unwrap_or_else(|| "full".to_string());
            let seconds: u64 = args
                .iter()
                .position(|a| a == "--seconds")
                .and_then(|i| args.get(i + 1))
                .and_then(|v| v.parse().ok())
                .unwrap_or(15);
            let fill = args.iter().any(|a| a == "--fill");
            let facts = args.iter().any(|a| a == "--facts");
            shell::preview(kind, seconds, fill, facts);
            0
        }
        Some("report") => report_cmd(&args[1..]),
        Some("replay") => replay_cmd(&args[1..]),
        Some("run") => {
            run::run(&args[1..]);
            0
        }
        Some("watch") => {
            watch::run(&args[1..]);
            0
        }
        #[cfg(windows)]
        Some("warmup") => {
            let out = args
                .iter()
                .position(|a| a == "--out")
                .and_then(|i| args.get(i + 1))
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join("recoup-warmup.txt"));
            shell::warmup_report(out);
            0
        }
        #[cfg(windows)]
        Some("bench") => {
            let out = args
                .iter()
                .position(|a| a == "--out")
                .and_then(|i| args.get(i + 1))
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join("recoup-bench.json"));
            let runs: u32 = args
                .iter()
                .position(|a| a == "--runs")
                .and_then(|i| args.get(i + 1))
                .and_then(|v| v.parse().ok())
                .unwrap_or(10);
            let path = config_path(&args);
            let loaded = config::load_file(&path);
            if args.iter().any(|a| a == "--kill-mid-blink") {
                shell::iris_fault_bench(out, false);
            } else if args.iter().any(|a| a == "--stall") {
                shell::iris_fault_bench(out, true);
            } else {
                let with_layer = !args
                    .iter()
                    .any(|a| a == "--layer" && args.iter().any(|b| b == "off"));
                shell::iris_bench(out, runs, loaded.config, with_layer);
            }
            0
        }
        #[cfg(windows)]
        Some("gui") => {
            gui_cmd(&args[1..]);
            0
        }
        Some("--help") | Some("-h") | None => {
            usage();
            0
        }
        Some(other) => {
            eprintln!("未知子命令 `{other}`");
            usage();
            2
        }
    };
    std::process::exit(code);
}

fn usage() {
    println!(
        "喘息 / Recoup\n\
         \n\
         用法:\n\
         \x20 recoup selftest                    环境、配置、DB、各信号是否可取（事实依据）\n\
         \x20 recoup config check [--strict] [--dump-effective] [--config PATH]\n\
         \x20 recoup config init  [--config PATH]  生成带注释的默认配置\n\
         \x20 recoup report [--json] [--config PATH]  周报：按模式分段 + A1/A2/A3 判定 + 数据质量\n\
         \x20 recoup replay [--demo] [--hours N] [--config PATH]\n\
         \x20 recoup run [--config PATH]          无窗口跑一天（先把采集层验证掉）\n\
         \x20 recoup watch [--config PATH]        信号实时流（按一次 Win+L 就能验锁屏链路）\n\
         \x20 recoup gui   [--config PATH]        窗口 + 托盘 + 全局按键（Windows）\n\
         \x20 recoup bench [--runs N] [--out PATH] 眨眼延迟 p50/p95 + 常驻层开销（Windows）\n\
         "
    );
}

/// 配置文件默认位置。
pub fn default_config_path() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("recoup").join("config.toml");
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("recoup").join("config.toml");
    }
    let home = std::env::var_os("HOME").unwrap_or_default();
    PathBuf::from(home)
        .join(".config")
        .join("recoup")
        .join("config.toml")
}

/// `--config PATH`，否则默认位置。
pub fn config_path(args: &[String]) -> PathBuf {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--config" {
            if let Some(p) = it.next() {
                return PathBuf::from(p);
            }
        }
    }
    default_config_path()
}

fn config_cmd(args: &[String]) -> i32 {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let path = config_path(args);
    match sub {
        "check" => {
            let strict = args.iter().any(|a| a == "--strict");
            let dump = args.iter().any(|a| a == "--dump-effective");
            let loaded = config::load_file(&path);
            if dump {
                println!("{}", config::dump_effective(&loaded));
            } else {
                println!("{}", config::render::check_report(&loaded));
            }
            for d in &loaded.diagnostics {
                if d.severity == Severity::Error {
                    eprintln!("{}", d.render());
                }
            }
            loaded.exit_code(strict)
        }
        "init" => {
            if path.exists() {
                eprintln!("已存在，不覆盖：{}", path.display());
                return 2;
            }
            if let Some(dir) = path.parent() {
                if let Err(e) = std::fs::create_dir_all(dir) {
                    eprintln!("建目录失败 {}: {e}", dir.display());
                    return 2;
                }
            }
            match std::fs::write(&path, config::default_config_toml()) {
                Ok(()) => {
                    println!("已写入 {}", path.display());
                    0
                }
                Err(e) => {
                    eprintln!("写入失败: {e}");
                    2
                }
            }
        }
        _ => {
            eprintln!(
                "用法: recoup config check|init [--strict] [--dump-effective] [--config PATH]"
            );
            2
        }
    }
}

/// `recoup report [--json] [--config PATH]`：一周后用来读结论。
fn report_cmd(args: &[String]) -> i32 {
    let path = config_path(args);
    let loaded = config::load_file(&path);
    let dir = expand_home(&loaded.config.general.data_dir);
    let store = match recoup_core::Store::open(dir.join("recoup.sqlite")) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("打开数据库失败 {}: {e}", dir.display());
            return 2;
        }
    };
    let events = match store.events() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("读事件失败: {e}");
            return 2;
        }
    };
    let r = recoup_core::build_report(
        &events,
        &loaded.config.ledger,
        loaded.config.policy.trusted_mode,
    );
    if args.iter().any(|a| a == "--json") {
        match serde_json::to_string_pretty(&r) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("序列化失败: {e}");
                return 2;
            }
        }
    } else {
        print!("{}", recoup_core::render_report(&r));
    }
    0
}

fn replay_cmd(args: &[String]) -> i32 {
    use recoup_core::event::{Event, EventKind};
    use recoup_core::schedule::SchedulePolicy;
    use recoup_core::{replay, ReplayOptions, MIN};

    let path = config_path(args);
    let loaded = config::load_file(&path);
    let policy = loaded.config.ledger;
    let sched = SchedulePolicy::from_config(&loaded.config);

    let hours: i64 = args
        .iter()
        .position(|a| a == "--hours")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(8);
    let demo = args.iter().any(|a| a == "--demo");
    let assume = match args
        .iter()
        .position(|a| a == "--assume")
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
    {
        Some("skip") => recoup_core::replay::Assume::Skip,
        Some("away") => recoup_core::replay::Assume::Away,
        _ => recoup_core::replay::Assume::Done,
    };
    println!("# 假设：{:?}（--assume done|skip|away）", assume);

    // `--demo`：脚本化的一天（09:00 开始工作，中间只有两次计划内休息）。
    let t0 = 1_700_000_000_000i64;
    let events: Vec<Event> = if demo {
        vec![
            Event::new(
                t0,
                EventKind::WorkStarted {
                    session_id: "demo".into(),
                },
            ),
            Event::new(
                t0 + 30 * MIN,
                EventKind::BreakSettled {
                    break_id: "demo-1".into(),
                    tier: recoup_core::Tier::Micro,
                    outcome: recoup_core::Outcome::Done,
                    actual_s: 30,
                    away_s: 0,
                    idle_s: 30,
                    confidence: recoup_core::Confidence::High,
                },
            ),
            Event::new(
                t0 + 90 * MIN,
                EventKind::BreakSkipped {
                    break_id: "demo-2".into(),
                    tier: recoup_core::Tier::Short,
                    reason: recoup_core::SkipReason::User("开会".into()),
                },
            ),
            Event::new(
                t0 + 150 * MIN,
                EventKind::AwayObserved {
                    occurrence_id: "demo-away".into(),
                    from_ms: t0 + 150 * MIN,
                    to_ms: t0 + 190 * MIN,
                    away_s: 40 * 60,
                    idle_s: 0,
                    confidence: recoup_core::Confidence::High,
                    source: "session_locked".into(),
                    strong: true,
                },
            ),
        ]
    } else {
        Vec::new()
    };

    let opts = ReplayOptions {
        step_ms: 30_000,
        until_ms: t0 + hours * 60 * MIN,
        natural_pause_after_ms: 60_000,
        assume,
    };
    let points = replay::replay(&events, &policy, &sched, &opts, |t, _b| {
        recoup_core::InputSnapshot::at(t)
    });
    print!("{}", recoup_core::replay::format_timeline_from(&points, t0));
    0
}

#[cfg(windows)]
fn gui_cmd(args: &[String]) {
    let path = config_path(args);
    let loaded = config::load_file(&path);
    let dir = expand_home(&loaded.config.general.data_dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("建目录失败 {}: {e}", dir.display());
        return;
    }
    println!("启动窗口/托盘模式（Ctrl+C 结束）。config={}", loaded.origin);
    shell::run(loaded.config.clone(), dir.join("recoup.sqlite"));
}

/// `~` 展开（配置里的 `data_dir`）。
pub fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .unwrap_or_default();
        return Path::new(&home).join(rest);
    }
    PathBuf::from(p)
}
