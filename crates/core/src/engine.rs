//! 采集与生命周期引擎：把平台信号变成**事实事件**。
//!
//! 职责：S4 的核心。`tick(&dyn Signals)` 采样一次环境，维护
//! ①工作会话 ②计划外自发离席窗口 ③当前休息的计时与证据划分，并产出事件流。
//!
//! 关键决策与为什么：
//! - **平台采样被 `Signals` trait 挡在外面**：引擎不碰任何 Win32 API，
//!   于是"区间划分 / 会话边界 / 离席判定"这些容易错的地方可以在 Linux 上单测。
//! - **区间必须互斥**：`away_s` 与 `idle_s` 由同一个 tick 决定归谁——
//!   离席证据优先，剩下的静止时间才算 idle。否则一条 60 秒的离席会同时进两栏，
//!   而账本那边的饱和只是最后一道保险，不该是唯一一道。
//! - **计划只决定什么时候提示，不决定什么算休息**：计划外的离席窗口
//!   （午休、接水）走同一个证据通道，产出 `AwayObserved`。
//! - **会话边界是事实**：`now - last_input ≥ session_gap` 时发
//!   `WorkEnded + SessionClosed`；账本据此清 `unrested_s`（而不是靠"事件间隔"猜）。
//! - **过场不计入休息时长**：`Enter`/`Exit` 是独立阶段，`Rest` 阶段才累加
//!   `rest_ms`；`notify_enter_done()` / `notify_exit_done()` 由 UI（或测试）驱动。
//!
//! 契约：`tick` 与各 `intent_*` 只往内部 outbox 写事件；调用方用 `drain()` 取走并
//! 落库（顺序即 `at_ms` 非递减）。引擎不做裁决之外的 IO。
//! 参见 docs/explanation/decisions.md「调度与自适应」「离席验证」、docs/explanation/break-lifecycle.md。

use crate::clock::Millis;
use crate::config::Config;
use crate::event::{Confidence, Enforce, Event, EventKind, Outcome, SkipReason, Tier};
use crate::ledger::Balance;
use crate::schedule::{due, InputSnapshot, SchedulePolicy};

/// 平台信号采样。实现者在 Windows 侧，全部返回**事实**。
pub trait Signals {
    fn now_ms(&self) -> Millis;
    /// 空闲秒数（`GetLastInputInfo`）。
    fn idle_s(&self) -> i64;
    /// 会话是否锁屏（WTS）。
    fn session_locked(&self) -> bool;
    /// 显示器是否关闭。
    fn display_off(&self) -> bool;
    /// 前台是否全屏视频/游戏（`SHQueryUserNotificationState`）——用于给 idle 降级。
    fn fullscreen_video(&self) -> bool;
    /// 最后一次用户输入的时刻。
    fn last_input_at_ms(&self) -> Millis;
    /// 当前是否处于"别弹提醒"的状态（全屏视频/演示）。返回原因，用于留痕。
    /// 注意：**抑制不是离席**——人在屏幕前看视频，不该被记成 away。
    fn suppression(&self) -> Option<&'static str> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    /// 预告期：不遮挡、不抢焦点，只是先打个招呼。
    PreAnnounce,
    /// 进入过场（不计入休息时长）。
    Enter,
    /// 休息稳态（计时在这里走）。
    Rest,
    /// 退出过场（不计入休息时长）。
    Exit,
}

struct Session {
    id: String,
    started_at_ms: Millis,
}

/// 一段计划外的离席窗口（还没够长到值得记账时先攒着）。
struct AwayWindow {
    from_ms: Millis,
    away_ms: i64,
    idle_ms: i64,
    confidence: Confidence,
    source: &'static str,
    /// 锁屏/显示器关闭 = 强证据；屏幕亮着但空闲 = 弱证据。
    strong: bool,
}

struct Running {
    id: String,
    tier: Tier,
    planned_ms: i64,
    min_ms: i64,
    enforce: Enforce,
    phase: Phase,
    phase_started_at_ms: Millis,
    rest_started_at_ms: Option<Millis>,
    last_tick_ms: Millis,
    rest_ms: i64,
    away_ms: i64,
    idle_ms: i64,
    /// 遮挡层（`enforce != none`）：人回到键鼠前时暂停计时。
    paused: bool,
    pause_reason: Option<&'static str>,
    /// 本次休息里"人在键鼠前"累计的毫秒数。到计划时长还没任何证据时提前收工，
    /// 否则一块不达标就永远挂着的遮罩会把会话/离席证据一起挡在外面。
    at_keyboard_ms: i64,
}

/// 当前休息的可视状态（HUD / 主题 `tick` 用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunningState {
    pub tier: Tier,
    /// 这一层计划的休息时长（毫秒）——过场层用它当谷底长度。
    pub planned_ms: i64,
    pub rest_ms: i64,
    pub away_ms: i64,
    pub idle_ms: i64,
    pub paused: bool,
    pub pause_reason: Option<&'static str>,
}

/// 引擎参数（从 `Config` 摘出来，避免引擎持有整个配置）。
#[derive(Clone, Debug, PartialEq)]
pub struct EngineConfig {
    pub session_gap_ms: i64,
    pub idle_threshold_ms: i64,
    pub break_idle_threshold_ms: i64,
    pub self_initiated_min_ms: i64,
    pub credit_self_initiated: bool,
    pub pre_announce_ms: i64,
    pub postpone_duration_ms: i64,
    pub postpone_max: u32,
    pub natural_pause_max_ms: i64,
    /// 哪些抑制原因生效（来自 `[inputs].suppress`）。
    pub suppress: Vec<String>,
    /// 哪些强信号生效（来自 `[inputs].away`）。
    pub away: Vec<String>,
}

impl EngineConfig {
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            session_gap_ms: cfg.inputs.session_gap_ms,
            idle_threshold_ms: cfg.inputs.idle_threshold_ms,
            break_idle_threshold_ms: cfg.inputs.break_idle_threshold_ms,
            self_initiated_min_ms: cfg.ledger.self_initiated_min_s * 1000,
            credit_self_initiated: cfg.ledger.credit_self_initiated,
            pre_announce_ms: cfg.interaction.pre_announce_ms,
            postpone_duration_ms: cfg.interaction.postpone_duration_ms,
            postpone_max: cfg.interaction.postpone_max.max(0) as u32,
            natural_pause_max_ms: cfg.inputs.idle_threshold_ms,
            suppress: cfg.inputs.suppress.clone(),
            away: cfg.inputs.away.clone(),
        }
    }
}

pub struct Engine {
    cfg: EngineConfig,
    sched: SchedulePolicy,
    session: Option<Session>,
    away: Option<AwayWindow>,
    running: Option<Running>,
    next_id: u64,
    deferred_until_ms: Option<Millis>,
    postpone_used: u32,
    /// 上一次采样看到的抑制原因（用于只在"进入"时留痕一次）。
    suppression: Option<&'static str>,
    /// 上一次 tick 看到的最后输入时刻（退出时算 SessionClosed 的 idle 时长）。
    last_input_at_ms: Millis,
    /// 抑制态结束的时刻（退出后要有一段 grace）。
    suppression_ended_at_ms: Option<Millis>,
    user_paused: bool,
    /// 上一次结算（完成/跳过/退出收尾）的时刻。冷却以**引擎自己**为准：
    /// 调用方的账本快照可能还没刷新，靠它挡不住"刚结算完又马上排一次"。
    last_settle_ms: Option<Millis>,
    /// id 的进程级前缀（秒）。事件流是跨进程共享的，`sess-1` / `short-brk-2`
    /// 这种每进程从 1 开始的重名会把派生表混在一起。
    run_token: u64,
    out: Vec<Event>,
}

impl Engine {
    pub fn new(cfg: &Config, sched: SchedulePolicy) -> Self {
        Self {
            cfg: EngineConfig::from_config(cfg),
            sched,
            session: None,
            away: None,
            running: None,
            next_id: 1,
            deferred_until_ms: None,
            postpone_used: 0,
            suppression: None,
            last_input_at_ms: 0,
            suppression_ended_at_ms: None,
            user_paused: false,
            last_settle_ms: None,
            run_token: 0,
            out: Vec::new(),
        }
    }

    /// 让 id 在跨进程的事件流里唯一。`gui` / `run` 启动时用当前时间调用一次。
    pub fn set_run_token(&mut self, token: Millis) {
        self.run_token = (token / 1000).max(0) as u64;
    }

    pub fn phase(&self) -> Phase {
        self.running
            .as_ref()
            .map(|r| r.phase)
            .unwrap_or(Phase::Idle)
    }

    pub fn in_break(&self) -> bool {
        self.running.is_some()
    }

    pub fn current_break_id(&self) -> Option<&str> {
        self.running.as_ref().map(|r| r.id.as_str())
    }

    /// 当前这次休息已获得的证据（给 HUD 显示"已获得休息 12s / 30s"用）。
    pub fn running_evidence(&self) -> Option<(i64, i64, i64)> {
        self.running
            .as_ref()
            .map(|r| (r.rest_ms, r.away_ms, r.idle_ms))
    }

    /// 当前休息的完整可视状态（含暂停与原因）。
    pub fn running_state(&self) -> Option<RunningState> {
        self.running.as_ref().map(|r| RunningState {
            tier: r.tier,
            planned_ms: r.planned_ms,
            rest_ms: r.rest_ms,
            away_ms: r.away_ms,
            idle_ms: r.idle_ms,
            paused: r.paused,
            pause_reason: r.pause_reason,
        })
    }

    /// 托盘"暂停"：这段时间别弹，但**继续记账**（暂停不是另一个刷账户的后门）。
    pub fn set_user_paused(&mut self, paused: bool) {
        self.user_paused = paused;
    }

    pub fn user_paused(&self) -> bool {
        self.user_paused
    }

    /// 热更新引擎参数（间隔、阈值、抑制原因等）。运行中的休息不受影响：
    /// 已开始的这次休息按开始时的事实走完。
    pub fn apply_config(&mut self, cfg: &Config) {
        self.cfg = EngineConfig::from_config(cfg);
    }

    /// 热更新调度策略（自适应的缩放系数也在这里换）。
    pub fn set_schedule(&mut self, sched: SchedulePolicy) {
        self.sched = sched;
    }

    /// 进程退出前的收尾：把进行中的休息与工作会话写成事件，避免留下"开了头没有尾"的记录。
    /// 返回的事件由调用方落库。
    pub fn shutdown(&mut self, now: Millis) {
        if let Some(r) = self.running.take() {
            if r.phase == Phase::Rest {
                self.out.push(Event::new(
                    now,
                    EventKind::BreakRestEnded {
                        break_id: r.id.clone(),
                    },
                ));
            }
            let outcome = if r.rest_ms >= r.min_ms {
                Outcome::Done
            } else {
                Outcome::Partial
            };
            let confidence = if r.away_ms > 0 {
                Confidence::High
            } else {
                Confidence::Medium
            };
            self.out.push(Event::new(
                now,
                EventKind::BreakSettled {
                    break_id: r.id,
                    tier: r.tier,
                    outcome,
                    actual_s: r.rest_ms / 1000,
                    away_s: r.away_ms / 1000,
                    idle_s: r.idle_ms / 1000,
                    confidence,
                },
            ));
        }
        if let Some(sess) = self.session.take() {
            let after_idle_s = (now - self.last_input_at_ms).max(0) / 1000;
            self.out.push(Event::new(
                now,
                EventKind::WorkEnded {
                    session_id: sess.id.clone(),
                },
            ));
            self.out.push(Event::new(
                now,
                EventKind::SessionClosed {
                    session_id: sess.id,
                    after_idle_s,
                },
            ));
        }
        self.last_settle_ms = Some(now);
        self.deferred_until_ms = None;
        self.postpone_used = 0;
    }

    /// 当前抑制原因（托盘图标/selftest 用）。
    pub fn suppression(&self) -> Option<&'static str> {
        self.suppression
    }

    /// 本轮已经连续推后了几次（控制平面要显示"已达推后上限"）。
    pub fn postpone_used(&self) -> u32 {
        self.postpone_used
    }

    pub fn drain(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.out)
    }

    fn id(&mut self, prefix: &str) -> String {
        let n = self.next_id;
        self.next_id += 1;
        format!("{prefix}-{}-{n}", self.run_token)
    }

    // ------------------------------------------------------------ 主循环

    /// 采样一次。`balance` 由调用方从账本取（引擎不持有账本状态）。
    pub fn tick(&mut self, sig: &dyn Signals, balance: &Balance) -> Vec<Event> {
        let now = sig.now_ms();
        let last_input = sig.last_input_at_ms();
        self.last_input_at_ms = last_input;
        let has = |name: &str| self.cfg.away.iter().any(|s| s == name);
        let strong_away = (has("session_locked") && sig.session_locked())
            || (has("display_off") && sig.display_off());
        let idle_away =
            has("idle") && !strong_away && sig.idle_s() * 1000 >= self.cfg.idle_threshold_ms;

        // 抑制态：全屏/演示/用户暂停。只在"进入"时留痕一次。
        let sup = if self.user_paused {
            Some("user_paused")
        } else {
            // 配置决定哪些抑制原因生效（未知原因在 config check 里就报错了）
            sig.suppression()
                .filter(|r| self.cfg.suppress.iter().any(|s| s == r))
        };
        if self.running.is_none() && sup != self.suppression {
            if let Some(reason) = sup {
                self.out.push(Event::new(
                    now,
                    EventKind::BreakSuppressed {
                        reason: reason.to_string(),
                    },
                ));
            }
        }
        if self.suppression.is_some() && sup.is_none() {
            // 抑制刚结束：记下时刻，让调度器给一段 grace
            self.suppression_ended_at_ms = Some(now);
        }
        self.suppression = sup;

        if self.running.is_some() {
            self.advance_break(sig, now, strong_away, idle_away);
        } else if self.suppression.is_some() {
            // 抑制期间**不产出离席证据**：人在屏幕前看视频/演示，不是离开。
            // 已经打开一半的窗口直接丢弃——宁可少记，不可把"在看"记成"走开了"。
            self.away = None;
        } else {
            self.advance_away(sig, now, last_input, strong_away, idle_away);
        }

        // 会话边界与休息互不干扰：休息里不判会话（休息本身不产生工作事件）。
        if self.running.is_none() {
            self.advance_session(now, last_input);
        }

        // 该不该起一次计划内休息。
        // 冷却以引擎自己记的时刻为准：调用方的账本快照可能还是结算之前的
        // （`store.balance()` 有节流），只看 `balance.last_settled_at_ms`
        // 会漏掉"刚结算完"，于是每次休息结束 1 秒后就又排一次。
        let cooling = self
            .last_settle_ms
            .map(|t| now - t < self.sched.cooldown_s * 1000)
            .unwrap_or(false);
        if self.running.is_none() && !cooling {
            let snap = self.snapshot(sig, now, last_input, balance);
            if let Some(d) = due(balance, &snap, &self.sched) {
                let id = self.id(&format!("{}-{}", d.tier.as_str(), "brk"));
                self.out.push(Event::new(
                    now,
                    EventKind::BreakScheduled {
                        break_id: id.clone(),
                        tier: d.tier,
                        planned_s: d.planned_s,
                    },
                ));
                let rule = self
                    .sched
                    .tiers
                    .iter()
                    .find(|r| r.tier == d.tier)
                    .copied()
                    .unwrap_or(crate::schedule::TierRule {
                        tier: d.tier,
                        when: crate::config::WhenCfg {
                            every_ms: None,
                            work_continuous_ms: None,
                            debt_over_ms: None,
                            natural_pause: false,
                        },
                        planned_s: d.planned_s,
                        min_s: 0,
                        enforce: Enforce::None,
                    });
                self.running = Some(Running {
                    id,
                    tier: d.tier,
                    planned_ms: d.planned_s * 1000,
                    min_ms: rule.min_s * 1000,
                    enforce: rule.enforce,
                    phase: Phase::PreAnnounce,
                    phase_started_at_ms: now,
                    rest_started_at_ms: None,
                    last_tick_ms: now,
                    rest_ms: 0,
                    away_ms: 0,
                    idle_ms: 0,
                    paused: false,
                    pause_reason: None,
                    at_keyboard_ms: 0,
                });
            }
        }

        // 预告期到点 → 进入过场
        if let Some(r) = &self.running {
            if r.phase == Phase::PreAnnounce
                && now - r.phase_started_at_ms >= self.cfg.pre_announce_ms
            {
                let id = r.id.clone();
                if let Some(r) = self.running.as_mut() {
                    r.phase = Phase::Enter;
                    r.phase_started_at_ms = now;
                }
                let _ = id;
            }
        }

        self.drain()
    }

    /// 进入过场演完（UI 调用；测试里直接调）。
    pub fn notify_enter_done(&mut self, now: Millis) {
        if let Some(r) = self.running.as_mut() {
            if r.phase == Phase::Enter {
                r.phase = Phase::Rest;
                r.rest_started_at_ms = Some(now);
                r.last_tick_ms = now;
                self.out.push(Event::new(
                    now,
                    EventKind::BreakRestStarted {
                        break_id: r.id.clone(),
                        tier: r.tier,
                        planned_s: r.planned_ms / 1000,
                        min_s: r.min_ms / 1000,
                    },
                ));
            }
        }
    }

    /// 退出过场演完 → 结算。
    pub fn notify_exit_done(&mut self, now: Millis) {
        let Some(r) = self.running.take() else {
            return;
        };
        let outcome = if r.rest_ms >= r.min_ms {
            Outcome::Done
        } else {
            Outcome::Partial
        };
        // 置信度由证据决定：只有强证据（away）才是 high；纯 idle 是 medium。
        let confidence = if r.away_ms > 0 {
            Confidence::High
        } else {
            Confidence::Medium
        };
        self.out.push(Event::new(
            now,
            EventKind::BreakSettled {
                break_id: r.id,
                tier: r.tier,
                outcome,
                actual_s: r.rest_ms / 1000,
                away_s: r.away_ms / 1000,
                idle_s: r.idle_ms / 1000,
                confidence,
            },
        ));
        self.last_settle_ms = Some(now);
        self.deferred_until_ms = None;
        self.postpone_used = 0;
    }

    /// 用户选了"跳过"（必须带理由）。
    pub fn intent_skip(
        &mut self,
        now: Millis,
        reason: &str,
    ) -> Result<(), crate::event::EmptyReason> {
        // 先校验再改状态：否则一个空理由会把当前休息"吞掉"而不留任何事件。
        let Some(r) = self.running.as_ref() else {
            return Ok(());
        };
        let ev = Event::break_skipped_user(now, r.id.clone(), r.tier, reason)?;
        self.running = None;
        self.out.push(ev);
        self.last_settle_ms = Some(now);
        self.postpone_used = 0;
        Ok(())
    }

    /// 应急出口：不算用户选的理由，写固定常量。
    pub fn intent_emergency(&mut self, now: Millis) {
        if let Some(r) = self.running.take() {
            self.out.push(Event::break_skipped_system(
                now,
                r.id,
                r.tier,
                SkipReason::Emergency,
            ));
            self.last_settle_ms = Some(now);
        }
    }

    /// 推后。返回是否被接受（超过上限就不接受）。
    pub fn intent_postpone(&mut self, now: Millis) -> bool {
        let Some(r) = self.running.as_mut() else {
            return false;
        };
        if self.postpone_used >= self.cfg.postpone_max {
            return false;
        }
        self.postpone_used += 1;
        let (id, tier) = (r.id.clone(), r.tier);
        self.out.push(Event::new(
            now,
            EventKind::BreakPostponed {
                break_id: id,
                tier,
                seconds: self.cfg.postpone_duration_ms / 1000,
            },
        ));
        self.deferred_until_ms = Some(now + self.cfg.postpone_duration_ms);
        self.running = None;
        true
    }

    /// 长按结束键（≥ 阈值）。达标前结束记为 partial。
    pub fn intent_hold_end(&mut self, now: Millis) {
        let Some(r) = self.running.as_ref() else {
            return;
        };
        if r.phase != Phase::Rest {
            return;
        }
        // 口径：**min_duration 之前**长按 = 提前结束（系统常量 `hold_end`）；
        // 之后长按 = 正常收尾（Done）。单列这个常量是因为长按是"我不想等"的出口，
        // 它被用得多不多直接反映摩擦设得合不合适，不能混进"用户选了理由的跳过"。
        if r.rest_ms < r.min_ms {
            let (id, tier) = (r.id.clone(), r.tier);
            self.running = None;
            self.out.push(Event::break_skipped_system(
                now,
                id,
                tier,
                SkipReason::HoldEnd,
            ));
            self.last_settle_ms = Some(now);
            return;
        }
        if let Some(r) = self.running.as_mut() {
            r.phase = Phase::Exit;
            r.phase_started_at_ms = now;
            self.out.push(Event::new(
                now,
                EventKind::BreakRestEnded {
                    break_id: r.id.clone(),
                },
            ));
        }
    }

    // ------------------------------------------------------------ 内部

    fn snapshot(
        &self,
        sig: &dyn Signals,
        now: Millis,
        last_input: Millis,
        _balance: &Balance,
    ) -> InputSnapshot {
        let since_input = now - last_input;
        InputSnapshot {
            now_ms: now,
            idle_s: sig.idle_s(),
            // 自然停顿：手停下来了，但还没到"离席"的程度
            natural_pause: since_input >= 1000 && since_input < self.cfg.idle_threshold_ms,
            in_break: self.running.is_some(),
            deferred_until_ms: self.deferred_until_ms,
            postpone_used: self.postpone_used,
            session_started_at_ms: self.session.as_ref().map(|s| s.started_at_ms),
            suppressed: self.suppression.is_some(),
            suppression_ended_at_ms: self.suppression_ended_at_ms,
        }
    }

    fn confidence(&self, sig: &dyn Signals, strong_away: bool) -> (Confidence, &'static str) {
        if strong_away {
            // 锁屏/显示器关闭永不可降级：人不可能还坐在桌前。
            let src = if sig.session_locked() {
                "session_locked"
            } else {
                "display_off"
            };
            return (Confidence::High, src);
        }
        // 屏幕亮着但空闲 = 弱证据：可能走了，也可能正在读文档。
        // 全屏视频在这里不再额外降级（它已经在 medium 上了），信号只进 selftest 与周报。
        let _ = sig.fullscreen_video();
        (Confidence::Medium, "idle")
    }

    fn advance_away(
        &mut self,
        sig: &dyn Signals,
        now: Millis,
        _last_input: Millis,
        strong_away: bool,
        idle_away: bool,
    ) {
        let away_now = strong_away || idle_away;
        match (self.away.as_mut(), away_now) {
            (Some(w), true) => {
                let delta = (now - (w.from_ms + w.away_ms + w.idle_ms)).max(0);
                // 强证据记 away，弱证据记 idle —— 两栏的含义不同，不能混。
                if strong_away {
                    w.away_ms += delta;
                } else {
                    w.idle_ms += delta;
                }
            }
            (Some(_), false) => {
                let w = self.away.take().expect("checked");
                self.emit_away(w, now);
            }
            (None, true) => {
                let (confidence, source) = self.confidence(sig, strong_away);
                self.away = Some(AwayWindow {
                    from_ms: now,
                    away_ms: 0,
                    idle_ms: 0,
                    confidence,
                    source,
                    strong: strong_away,
                });
            }
            (None, false) => {}
        }
    }

    fn emit_away(&mut self, mut w: AwayWindow, now: Millis) {
        let total = now - w.from_ms;
        if !self.cfg.credit_self_initiated {
            return;
        }
        if total < self.cfg.self_initiated_min_ms {
            return;
        }
        w.away_ms = w.away_ms.max(0);
        let occurrence_id = self.id("away");
        self.out.push(Event::new(
            now,
            EventKind::AwayObserved {
                occurrence_id,
                from_ms: w.from_ms,
                to_ms: now,
                away_s: w.away_ms / 1000,
                idle_s: w.idle_ms / 1000,
                confidence: w.confidence,
                source: w.source.to_string(),
                strong: w.strong,
            },
        ));
    }

    fn advance_session(&mut self, now: Millis, last_input: Millis) {
        let gap = now - last_input;
        if gap >= self.cfg.session_gap_ms {
            if let Some(s) = self.session.take() {
                self.out.push(Event::new(
                    now,
                    EventKind::WorkEnded {
                        session_id: s.id.clone(),
                    },
                ));
                self.out.push(Event::new(
                    now,
                    EventKind::SessionClosed {
                        session_id: s.id,
                        after_idle_s: gap / 1000,
                    },
                ));
            }
        } else if self.session.is_none() {
            let id = self.id("sess");
            self.session = Some(Session {
                id: id.clone(),
                started_at_ms: now,
            });
            self.out
                .push(Event::new(now, EventKind::WorkStarted { session_id: id }));
        }
    }

    fn advance_break(
        &mut self,
        sig: &dyn Signals,
        now: Millis,
        strong_away: bool,
        _idle_away: bool,
    ) {
        let (delta, phase, done) = {
            let r = self.running.as_ref().expect("checked");
            let delta = (now - r.last_tick_ms).max(0);
            (delta, r.phase, r.rest_ms >= r.planned_ms)
        };
        if let Some(r) = self.running.as_mut() {
            r.last_tick_ms = now;
            if phase == Phase::Rest {
                // 证据分级必须在这里落地：
                // - 强证据（锁屏/熄屏）记 away；
                // - 屏幕亮着但输入停了记 idle（半额信用）；
                // - 人在键鼠前：**遮挡层暂停计时**（没有遮挡的微休息照常走完，
                //   否则那块打不通的暗场会一直挂着）。
                let idle_now =
                    !strong_away && sig.idle_s() * 1000 >= self.cfg.break_idle_threshold_ms;
                let at_keyboard = !strong_away && !idle_now;
                let blocking = r.enforce != Enforce::None;
                r.paused = blocking && at_keyboard;
                r.pause_reason = if r.paused { Some("at_keyboard") } else { None };
                if r.paused {
                    r.at_keyboard_ms += delta;
                } else {
                    r.rest_ms += delta;
                }
                if strong_away {
                    r.away_ms += delta;
                } else if idle_now {
                    r.idle_ms += delta;
                }
            }
        }
        // 到了计划时长 → 收工（进入退出过场）
        let finished = self
            .running
            .as_ref()
            .map(|r| r.phase == Phase::Rest && r.rest_ms >= r.planned_ms)
            .unwrap_or(false);
        // 在键鼠前耗掉一整个计划时长：这块遮罩不会自己好，提前按 partial 收工。
        // 不这么做的话，人一直打字就永远停在 Rest，会话与离席证据都被挡在外面。
        let stalled = self
            .running
            .as_ref()
            .map(|r| {
                r.phase == Phase::Rest
                    && r.at_keyboard_ms >= r.planned_ms.max(1)
                    && r.rest_ms < r.planned_ms
            })
            .unwrap_or(false);
        if stalled {
            if let Some(r) = self.running.as_mut() {
                r.phase = Phase::Exit;
                r.phase_started_at_ms = now;
                let id = r.id.clone();
                self.out
                    .push(Event::new(now, EventKind::BreakRestEnded { break_id: id }));
            }
            return;
        }
        if finished || done {
            if let Some(r) = self.running.as_mut() {
                r.phase = Phase::Exit;
                r.phase_started_at_ms = now;
                let id = r.id.clone();
                self.out
                    .push(Event::new(now, EventKind::BreakRestEnded { break_id: id }));
            }
        }
    }
}

#[cfg(test)]
mod tests;
