//! 账本：债的累积与偿还。
//!
//! 职责：`reduce(events, policy, clock) -> Balance` 是**纯函数**——给定事件流、
//! 策略、时钟，算出当前余额。没有 IO、没有全局状态、没有 `now()` 直读。
//!
//! 关键决策与为什么：
//! - **债只在被验证的休息后减少**：`debt_s` 只被 `BreakSettled` 的信用削减，
//!   而且 `credited_s == 0` 时一动不动。跳过/关窗口/进程被杀都只是"没有 settle
//!   事件"或"零信用事件"，结构上不可能清债——A2 不是靠约定，是靠数据流。
//! - **信用由证据决定，不由 `enforce` 决定**（2026-09-10 裁定）：
//!   `credit = away_s × repay_ratio[confidence] + idle_s × repay_medium`，
//!   其中 idle 项只在该层采信 idle 时存在（`accepts_idle`；long 不采信）。
//!   为什么把 `enforce` 摘出去：`enforce` 是"呈现与关闭成本"的语义，一混用就会出现
//!   「覆盖层挂着、人打着字也能拿满额信用」——微休息是最高频的一层，
//!   那样账本里大部分证据都是未验证的，周报上的"他到底走开了没有"直接虚报。
//!   由此三件事同时成立：打字穿过 dim = 0 信用；在工位看视频 = idle 拿部分信用；
//!   真离席 = 满额（音乐在放等 downrank 信号则减半）。
//! - **`unrested_s`（连续未获得有效休息的工作时长）**单独记，只在
//!   `credited_s ≥ min_credit_s` 时清零，跳过与"零信用完成"都不清零。
//!   为什么：长层的 `when` 必须用它而不是"进入过休息页后的时长"，否则打个字
//!   穿过微休息就把长休息的触发条件刷掉了；它同时是周报的头号数字。
//! - **`Ratio` 用整数分数**而不是 f64：`1/60` 的债在几百次事件后不能漂移。
//! - **`debt_cap_s` 与"一次长休息能还清的量"对齐**（默认 5 分钟）。
//!   为什么：按 1/60 累积，旧上限 2h 需要连续工作 120 小时才碰到——那个上限事实上
//!   不存在；上限存在的意义是"再糟也只欠一次长休息"。
//! - **今天**由 `utc_offset_min` 显式给出而不是问系统时区：保持纯函数。
//!
//! 契约：事件必须按 `at_ms` 非递减顺序传入（`store::events()` 已保证）；
//! 同一 `break_id` 的 settle 只应出现一次。
//! 参见 docs/explanation/decisions.md「机制与账本」、docs/explanation/break-lifecycle.md。

use serde::{Deserialize, Serialize};

use crate::clock::{Clock, Millis, DAY};
use crate::event::{Confidence, Enforce, Event, EventKind, Outcome, Tier};

/// 整数分数，避免浮点漂移。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ratio {
    pub num: i64,
    pub den: i64,
}

impl Ratio {
    pub const ONE: Ratio = Ratio { num: 1, den: 1 };
    pub const ZERO: Ratio = Ratio { num: 0, den: 1 };

    /// 构造分数。`den == 0` 会被归一成 ZERO（宁可少记债也不 panic）。
    pub const fn new(num: i64, den: i64) -> Self {
        if den == 0 {
            Ratio::ZERO
        } else {
            Ratio { num, den }
        }
    }

    /// 约分（`1000/1000` → `1/1`）。只用于让"相等"看起来也相等。
    pub fn reduced(self) -> Ratio {
        fn gcd(a: i64, b: i64) -> i64 {
            if b == 0 {
                a.abs().max(1)
            } else {
                gcd(b, a % b)
            }
        }
        if self.den == 0 {
            return Ratio::ZERO;
        }
        let g = gcd(self.num, self.den);
        Ratio {
            num: self.num / g,
            den: self.den / g,
        }
    }

    /// 按分数缩放（向下取整）。负数保留符号。
    pub fn apply(self, v: i64) -> i64 {
        if self.den == 0 {
            0
        } else {
            v.saturating_mul(self.num) / self.den
        }
    }
}

impl Default for Ratio {
    fn default() -> Self {
        Ratio::ONE
    }
}

/// 单层的策略。放在 policy 里而不是事件里：事件记事实，策略记当时的规矩，
/// 换策略后重算历史才不会自相矛盾。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TierPolicy {
    /// **只用于呈现与关闭成本**（要不要遮挡、要不要长按），不参与信用计算。
    pub enforce: Enforce,
    /// 计划时长（秒）。调度用。
    pub planned_s: i64,
    /// 达标门槛（秒）：`actual_s` 到这条线才算"完成"。
    pub min_s: i64,
    /// 仅 `enforce = away` 用：信用到这条线才算真离席。
    pub require_away_s: i64,
    /// 是否采信 idle 证据。micro/short 采信；long 不采信（它的义务就是离席）。
    pub accepts_idle: bool,
    /// 清零 `unrested_s` 所需的最低信用（默认 ≈ `min_s / 2`；long 用 `require_away_s`）。
    pub min_credit_s: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tiers {
    pub micro: TierPolicy,
    pub short: TierPolicy,
    pub long: TierPolicy,
}

impl Tiers {
    pub fn get(&self, tier: Tier) -> &TierPolicy {
        match tier {
            Tier::Micro => &self.micro,
            Tier::Short => &self.short,
            Tier::Long => &self.long,
        }
    }
}

/// 账本策略（S2 由 `config.toml` 的 `[ledger]` / `[breaks]` 填充）。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LedgerPolicy {
    /// 基础工作间隔（秒）。调度器据此决定"何时该弹"，账本不用它。
    pub base_interval_s: i64,
    /// 债的上限（秒）。默认与"一次长休息能还清的量"对齐。
    pub debt_cap_s: i64,
    /// 每工作一秒累积多少债（默认 1/60：工作 30 分钟 → 30 秒债 ≈ 一次微休息）。
    pub accrue_per_work_s: Ratio,
    /// 高置信度离席的偿还比例。
    pub repay_high: Ratio,
    /// 中等证据（idle，或被 downrank 的离席）的偿还比例。
    pub repay_medium: Ratio,
    /// 债是否跨天结转。**默认 false**：睡眠是终极休息，周一早上不该先欠 5 分钟。
    pub carry_over: bool,
    /// 本地时区相对 UTC 的分钟偏移，决定"哪天算今天"。
    pub utc_offset_min: i32,
    /// 是否把**计划外的自发离席**也计入信用（默认开）。关掉它只是少记，
    /// 不会让"关掉 UI 就不清债"这条变松。
    pub credit_self_initiated: bool,
    /// 自发离席的最短时长（秒）。短于此不值得记一笔。
    pub self_initiated_min_s: i64,
    /// 单个工作区间的上限（秒）。默认 4 小时。
    ///
    /// 为什么必须在账本这一层设上限：事件只有边界，没有心跳。进程被 Ctrl+C 杀掉、
    /// 机器半夜休眠、换了一天再启动，都会留下一个"开着"的工作区间；若照单全收，
    /// 一次重启就能把 55 天记成连续工作（实测出现过 1315 小时）。
    /// 超过这个跨度就不是"一直在工作"，中间一定有睡眠或进程死亡——只按上限记，
    /// 并把 `unrested_s` 清零、连续段闭合。
    ///
    /// 4 小时而不是 `[inputs].session_gap`：抑制态（全屏看片/开会）期间没有事件，
    /// 那是合法的长跨度，用 30 分钟会把它砍掉。4 小时只拦"不可能一直工作"的空档。
    pub max_work_span_s: i64,
    pub tiers: Tiers,
}

impl Default for LedgerPolicy {
    fn default() -> Self {
        Self {
            base_interval_s: 30 * 60,
            debt_cap_s: 5 * 60,
            accrue_per_work_s: Ratio::new(1, 60),
            repay_high: Ratio::ONE,
            repay_medium: Ratio::new(1, 2),
            carry_over: false,
            utc_offset_min: 0,
            credit_self_initiated: true,
            self_initiated_min_s: 2 * 60,
            max_work_span_s: 4 * 60 * 60,
            tiers: Tiers {
                micro: TierPolicy {
                    enforce: Enforce::None,
                    planned_s: 30,
                    min_s: 25,
                    require_away_s: 0,
                    accepts_idle: true,
                    min_credit_s: 12,
                },
                short: TierPolicy {
                    enforce: Enforce::HoldKey,
                    planned_s: 90,
                    min_s: 40,
                    require_away_s: 0,
                    accepts_idle: true,
                    min_credit_s: 20,
                },
                long: TierPolicy {
                    enforce: Enforce::Away,
                    planned_s: 5 * 60,
                    min_s: 60,
                    require_away_s: 4 * 60,
                    accepts_idle: false,
                    min_credit_s: 240,
                },
            },
        }
    }
}

impl LedgerPolicy {
    /// 离席证据按置信度取偿还比例。
    pub fn repay_ratio(&self, c: Confidence) -> Ratio {
        match c {
            Confidence::High => self.repay_high,
            Confidence::Medium => self.repay_medium,
        }
    }
}

/// 账本余额（给 UI / 周报 / 调度看的那份）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Balance {
    /// 未偿还的休息债（秒）。
    pub debt_s: i64,
    /// 连续未获得有效休息的工作时长（秒）。跨天不清零——它是一条连续记录。
    pub unrested_s: i64,
    /// 当前"连续在工位"段落的时长（秒）。与 `unrested_s` 的区别：它含未达标的
    /// 微休息打断之前的部分，且在工作区间结束时归零。
    pub current_streak_s: i64,
    /// 今天累计工作时间（秒）。
    pub work_s: i64,
    /// 今天累计离席（秒，原始值，未打折扣）。
    pub away_s: i64,
    /// 今天累计信用（秒，已按证据打折）。
    pub credited_s: i64,
    /// 今天完成次数。
    pub taken: u32,
    /// 今天跳过次数。
    pub skipped: u32,
    /// 今天部分完成次数。
    pub partial: u32,
    /// 今天记入的**自发离席**笔数（与计划内休息分开看）。
    pub self_initiated: u32,
    /// 被拒的重复/重叠离席观测数（诊断用：不为 0 说明采集层区间划分有问题）。
    pub rejected_overlaps: u32,
    /// 连续跳过次数（调度器的"下次提前"用它）。
    pub skip_streak: u32,
    /// 今天最长连续在工位时段（秒）。
    pub max_work_streak_s: i64,
    /// 最近一次结算时刻。
    pub last_settled_at_ms: Option<Millis>,
    /// 最近一次"有效休息"（`credited_s ≥ min_credit_s`）的时刻。
    pub last_effective_rest_at_ms: Option<Millis>,
}

/// 一次休息结算时已知的**事实**（不含任何裁定）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestFacts {
    pub outcome: Outcome,
    /// 休息计时器实际走过的秒数（过场不计）。
    pub actual_s: i64,
    /// 验证到的离席秒数。
    pub away_s: i64,
    /// 休息窗口内"输入已停 ≥ 阈值"累计的秒数。
    pub idle_s: i64,
    /// 离席证据的置信度（被 downrank 信号打过折的是 medium）。
    pub confidence: Confidence,
}

impl RestFacts {
    /// 便捷构造：只关心离席的调用方（例如只测 away 的用例）。
    pub fn away(outcome: Outcome, actual_s: i64, away_s: i64, confidence: Confidence) -> Self {
        Self {
            outcome,
            actual_s,
            away_s,
            idle_s: 0,
            confidence,
        }
    }
}

/// 一次休息的信用（纯函数，单测直接打它）。
///
/// `credit = away_s × repay_ratio[confidence] + idle_s × repay_medium`（idle 项
/// 只在该层采信时存在），**并饱和在 `actual_s × repay_high`**。
///
/// 为什么要有那道饱和（2026-09-10 裁定 b）：`away_s` 与 `idle_s` 是两个独立字段，
/// 而"离席的那 60 秒"天然也满足"输入已停 ≥ 阈值"。不饱和的话一条 60 秒的离席会拿到
/// 1.5 倍信用。饱和让"两个证据叠加超过高置信度上限"变成**不可能**，
/// 而不是靠调用方自觉。`idle_s` 的准确定义（离席之外的静止时间）由产生方保证。
///
/// `Skipped` 永远 0 信用——跳过的休息不能还债。
pub fn credit_for(tier: &TierPolicy, facts: RestFacts, policy: &LedgerPolicy) -> i64 {
    if facts.outcome == Outcome::Skipped {
        return 0;
    }
    let away = policy
        .repay_ratio(facts.confidence)
        .apply(facts.away_s.max(0));
    let idle = if tier.accepts_idle {
        policy.repay_medium.apply(facts.idle_s.max(0))
    } else {
        0
    };
    let high_cap = policy.repay_high.apply(facts.actual_s.max(0));
    (away + idle).max(0).min(high_cap)
}

/// 这次休息是否"有效"（清 `unrested_s`、打断连续在工位段、记 `last_effective_rest`）。
///
/// `require_away_s` 是额外门槛：长层要求真实离席够久，只有信用达标但没离席不算有效休息。
pub fn is_effective_rest(tier: &TierPolicy, credited_s: i64, away_s: i64) -> bool {
    tier.min_credit_s > 0 && credited_s >= tier.min_credit_s && away_s >= tier.require_away_s
}

/// 本地日序号（用于跨天重置）。
fn day_index(at_ms: Millis, utc_offset_min: i32) -> Millis {
    let off = i64::from(utc_offset_min) * 60 * 1000;
    (at_ms + off).div_euclid(DAY)
}

struct Fold {
    bal: Balance,
    day: Millis,
    /// 当前工作区间的起点（在工位）。
    work_open_at: Option<Millis>,
    /// 当前"连续在工位"段落的起点。
    streak_at: Option<Millis>,
    /// 已经记过信用的时间游标：任何 `from_ms < 游标` 的离席观测都算重叠，拒绝。
    credited_until_ms: Millis,
    /// 当前这次休息的 rest 段起点（用来把"连续在工作会话内"截在休息开始处，
    /// 而不是结算处——否则 30 秒的休息会被算进工作时长）。
    rest_started_at: Option<Millis>,
    /// 累积到不足一秒的零头（毫秒）。为什么要有：每次事件都 flush 一次工作时长，
    /// 若每次都把 <1s 截掉，事件多的时候会系统性少记债。
    accrued_ms: Millis,
    /// 会话是否还在进行。休息关闭工作区间后，结算时靠它决定要不要重新打开。
    session_active: bool,
}

impl Fold {
    fn new(now: Millis, policy: &LedgerPolicy) -> Self {
        Self {
            bal: Balance::default(),
            day: day_index(now, policy.utc_offset_min),
            work_open_at: None,
            streak_at: None,
            credited_until_ms: 0,
            rest_started_at: None,
            accrued_ms: 0,
            session_active: false,
        }
    }

    /// 跨天：重置当天计数；`carry_over = false` 时债也清零。
    /// **`unrested_s` 不重置**：它是"连续未有效休息"的时长，不是当天计数。
    fn roll_if_new_day(&mut self, at: Millis, policy: &LedgerPolicy) {
        let d = day_index(at, policy.utc_offset_min);
        if d == self.day {
            return;
        }
        self.day = d;
        self.bal.work_s = 0;
        self.bal.away_s = 0;
        self.bal.credited_s = 0;
        self.bal.taken = 0;
        self.bal.skipped = 0;
        self.bal.partial = 0;
        self.bal.max_work_streak_s = 0;
        self.bal.last_settled_at_ms = None;
        if !policy.carry_over {
            self.bal.debt_s = 0;
        }
    }

    /// 把"还开着的工作区间"推进到 `to`。
    ///
    /// 若这一段比 `max_work_span_s` 还长，只按上限累计，并按会话边界处理后续状态：
    /// 人不可能连续工作 55 天，中间一定是关机/睡眠/进程被杀。
    fn advance_work(&mut self, to: Millis, policy: &LedgerPolicy) {
        let Some(open) = self.work_open_at else {
            return;
        };
        if to <= open {
            return;
        }
        let cap_ms = policy.max_work_span_s.max(0) * 1000;
        if cap_ms > 0 && to - open > cap_ms {
            let cut = open + cap_ms;
            self.accrue_span(open, cut, policy);
            // 间隔超过会话阈值：把它当成一次会话边界，而不是"一直在工作"。
            self.close_streak(cut, policy);
            self.bal.unrested_s = 0;
            self.session_active = false;
            self.work_open_at = None;
        } else {
            self.accrue_span(open, to, policy);
            self.work_open_at = Some(to);
        }
    }

    /// 累计一段工作时段的债与统计（带亚秒零头，避免多次 flush 的截断漂移）。
    fn accrue_span(&mut self, from: Millis, to: Millis, policy: &LedgerPolicy) {
        if to <= from {
            return;
        }
        self.accrued_ms += to - from;
        let secs = self.accrued_ms / 1000;
        if secs <= 0 {
            return;
        }
        self.accrued_ms -= secs * 1000;
        self.bal.work_s += secs;
        self.bal.unrested_s += secs;
        let owed = policy.accrue_per_work_s.apply(secs);
        self.bal.debt_s = (self.bal.debt_s + owed).min(policy.debt_cap_s);
    }

    /// 连续段的右端点：同样受 `max_work_span_s` 约束。
    ///
    /// 为什么连续段也要截：进程被杀时不会有 `SessionClosed`，下一个 `WorkStarted`
    /// 之前也没有任何事件，`now - streak_at` 会算出整段空档（实测 55 天）。
    fn streak_end(&self, at: Millis, policy: &LedgerPolicy) -> Millis {
        let Some(start) = self.streak_at else {
            return at;
        };
        let cap_ms = policy.max_work_span_s.max(0) * 1000;
        if cap_ms > 0 {
            at.min(start + cap_ms)
        } else {
            at
        }
    }

    /// 结束"连续在工位"段落并刷新最长值。
    fn close_streak(&mut self, at: Millis, policy: &LedgerPolicy) {
        let Some(start) = self.streak_at else {
            return;
        };
        let end = self.streak_end(at, policy);
        self.streak_at = None;
        let secs = (end - start) / 1000;
        if secs > self.bal.max_work_streak_s {
            self.bal.max_work_streak_s = secs;
        }
    }
}

/// 把事件流折叠成余额。`clock` 只用于把"当前还开着的工作区间/连续段"算到此刻。
pub fn reduce(events: &[Event], policy: &LedgerPolicy, clock: &dyn Clock) -> Balance {
    let now = clock.now_ms();
    let mut f = Fold::new(now, policy);

    for ev in events {
        let at = ev.at_ms;
        f.roll_if_new_day(at, policy);
        // 先把这个"还开着的工作区间"推进到本事件时刻，再处理事件本身。
        // 为什么：结算是按*当时已经累积的债*扣的；若不先推进，先发生的还款会扣在
        // 空债上白白浪费，而工作债在最后被一次性补扣回来（实测差 30 秒以上）。
        // 上限也在这一步生效：跨天的空档不会被整段记成工作。
        f.advance_work(at, policy);
        match &ev.kind {
            EventKind::WorkStarted { .. } => {
                // 上一段区间（如果有）已经在 `advance_work` 里推进并结掉了——
                // 重复的 `WorkStarted` 意味着上一个进程没来得及收尾。
                f.session_active = true;
                f.work_open_at = Some(at);
                // 连续段**不**在 `WorkStarted` 上重置：锁屏 5 秒再解锁会写出
                // WorkEnded + WorkStarted，那不是会话边界（见下方 WorkEnded 的注释）。
                // 只有有效休息与会话边界能归零；崩溃留下的超长段由 `close_streak`
                // 的上限截断。
                if f.streak_at.is_none() {
                    f.streak_at = Some(at);
                }
            }
            EventKind::WorkEnded { .. } => {
                f.session_active = false;
                f.work_open_at = None;
                // 注意：**不**在这里打断"连续在工作会话内"段。
                // 为什么：锁屏 5 秒再解锁就能把长层的 `work_continuous` 触发条件刷掉，
                // 而按裁定，长层绑定的字段只允许在「有效休息」与「会话边界」上归零。
            }
            EventKind::SessionClosed { .. } => {
                f.session_active = false;
                // 会话结束：闭合工作区间与连续段，并把"连续未有效休息"归零。
                // 为什么归零：睡了一夜/午休一小时，本身就是最好的休息；
                // 不归零的话第二天第一件事是吃一次长休息，周报的"最长连续未休息"也被隔夜污染。
                f.work_open_at = None;
                f.close_streak(at, policy);
                f.bal.unrested_s = 0;
            }
            EventKind::BreakRestStarted { .. } => {
                // 休息期不累积债：在休息开始的时刻闭合工作区间。
                f.work_open_at = None;
                f.rest_started_at = Some(at);
            }
            EventKind::BreakRestEnded { .. } => {
                // 保留 rest_started_at 到结算再用（见 BreakSettled）。
            }
            EventKind::BreakSettled {
                tier,
                outcome,
                actual_s,
                away_s,
                idle_s,
                confidence,
                ..
            } => {
                let tp = *policy.tiers.get(*tier);
                let facts = RestFacts {
                    outcome: *outcome,
                    actual_s: *actual_s,
                    away_s: *away_s,
                    idle_s: *idle_s,
                    confidence: *confidence,
                };
                let credit = credit_for(&tp, facts, policy);
                let credit = credit.max(0);
                f.credited_until_ms = f.credited_until_ms.max(at);
                f.bal.away_s += (*away_s).max(0);
                f.bal.credited_s += credit;
                // 债的下限是 0：多还的部分不结转（"攒信用"会变成另一种可刷的指标）。
                f.bal.debt_s = (f.bal.debt_s - credit).max(0);
                f.bal.last_settled_at_ms = Some(at);
                match outcome {
                    Outcome::Done => {
                        f.bal.taken += 1;
                        f.bal.skip_streak = 0;
                    }
                    Outcome::Partial => {
                        f.bal.partial += 1;
                    }
                    Outcome::Skipped => {
                        f.bal.skipped += 1;
                        f.bal.skip_streak += 1;
                    }
                }
                if is_effective_rest(&tp, credit, (*away_s).max(0)) {
                    f.bal.last_effective_rest_at_ms = Some(at);
                    f.bal.unrested_s = 0;
                    // 只有 short / long 的有效休息才算"离开工位一段"，打断连续段。
                    // 微休息只是压暗屏幕，人还在工位；若也清零，short/long 的
                    // `work_continuous` 永远达不到，三层会退化成一层。
                    if *tier != Tier::Micro {
                        let streak_end = f.rest_started_at.take().unwrap_or(at);
                        f.close_streak(streak_end, policy);
                        if f.session_active {
                            f.streak_at = Some(at);
                        }
                    } else {
                        let _ = f.rest_started_at.take();
                    }
                }
                // 休息结束：会话还在就重新打开工作区间（退出过场不计入工作）。
                if f.session_active && f.work_open_at.is_none() {
                    f.work_open_at = Some(at);
                }
            }
            EventKind::AwayObserved {
                from_ms,
                to_ms,
                away_s,
                idle_s,
                confidence,
                strong,
                ..
            } => {
                if !policy.credit_self_initiated {
                    // 关掉开关：什么也不记（但也不清债）。
                } else if *to_ms <= f.credited_until_ms
                    || *from_ms < f.credited_until_ms
                    || *to_ms <= *from_ms
                {
                    // 与已记过的区间重叠：采集层应该保证互斥，这里拒绝并留痕。
                    f.bal.rejected_overlaps += 1;
                } else {
                    let total_s = (*to_ms - *from_ms) / 1000;
                    if total_s < policy.self_initiated_min_s {
                        // 太短，不值得记一笔（阈值判定也在这里兜一道）
                    } else {
                        let tp = TierPolicy {
                            enforce: Enforce::None,
                            planned_s: 0,
                            min_s: 0,
                            require_away_s: 0,
                            accepts_idle: true,
                            // 弱证据的 min_credit 用不上：清零只认强证据（见下）。
                            min_credit_s: 0,
                        };
                        let facts = RestFacts {
                            outcome: Outcome::Done,
                            actual_s: total_s,
                            away_s: *away_s,
                            idle_s: *idle_s,
                            confidence: *confidence,
                        };
                        let credit = credit_for(&tp, facts, policy).max(0);
                        f.bal.away_s += (*away_s).max(0);
                        f.bal.credited_s += credit;
                        f.bal.debt_s = (f.bal.debt_s - credit).max(0);
                        f.bal.self_initiated += 1;
                        f.credited_until_ms = *to_ms;
                        // **只有强证据能清零连续段**：屏幕亮着但空闲可能只是在读文档。
                        // 弱证据只还债——否则"天天读两分钟文档"的人永远收不到提醒。
                        if *strong {
                            f.bal.last_effective_rest_at_ms = Some(at);
                            f.bal.unrested_s = 0;
                            f.close_streak(at, policy);
                            if f.work_open_at.is_some() {
                                f.streak_at = Some(at);
                            }
                        }
                    }
                }
            }
            EventKind::BreakSkipped { .. } => {
                // 跳过只动计数，绝不动债与 unrested——这就是"关掉 UI ≠ 义务解除"。
                f.bal.skipped += 1;
                f.bal.skip_streak += 1;
                f.bal.last_settled_at_ms = Some(at);
                // 如果是在 Rest 里跳过，工作区间在 RestStarted 时已关闭，这里恢复。
                if f.session_active && f.work_open_at.is_none() {
                    f.work_open_at = Some(at);
                }
            }
            EventKind::BreakPostponed { .. } => {
                // 推后发生在 Rest 里时同样要恢复工作区间。
                if f.session_active && f.work_open_at.is_none() {
                    f.work_open_at = Some(at);
                }
            }
            EventKind::BreakScheduled { .. }
            | EventKind::Rating { .. }
            | EventKind::Hydration { .. }
            | EventKind::ThemeTimeout { .. }
            | EventKind::BreakSuppressed { .. }
            | EventKind::ConfigReloaded { .. } => {}
        }
    }

    // 把还开着的工作区间/连续段算到"现在"。
    f.advance_work(now, policy);
    let streak_end = f.streak_end(now, policy);
    f.bal.current_streak_s = f
        .streak_at
        .map(|s| ((streak_end - s) / 1000).max(0))
        .unwrap_or(0);
    f.close_streak(now, policy);
    f.bal
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{VirtualClock, HOUR, MIN, SEC};
    use crate::event::{Event, SkipReason};

    const T0: Millis = 1_700_000_000_000; // 固定起点，测试不受真实时间影响

    fn work(from: Millis, secs: i64, id: &str) -> Vec<Event> {
        vec![
            Event::new(
                from,
                EventKind::WorkStarted {
                    session_id: id.into(),
                },
            ),
            Event::new(
                from + secs * SEC,
                EventKind::WorkEnded {
                    session_id: id.into(),
                },
            ),
        ]
    }

    fn rest(from: Millis, secs: i64, id: &str) -> Vec<Event> {
        vec![
            Event::new(
                from,
                EventKind::BreakRestStarted {
                    break_id: id.into(),
                    tier: Tier::Short,
                    planned_s: 90,
                    min_s: 40,
                },
            ),
            Event::new(
                from + secs * SEC,
                EventKind::BreakRestEnded {
                    break_id: id.into(),
                },
            ),
        ]
    }

    /// 用 RestFacts 造 settle：`f(T0, facts)`
    fn settle_with(at: Millis, tier: Tier, facts: RestFacts) -> Event {
        Event::new(
            at,
            EventKind::BreakSettled {
                break_id: "b".into(),
                tier,
                outcome: facts.outcome,
                actual_s: facts.actual_s,
                away_s: facts.away_s,
                idle_s: facts.idle_s,
                confidence: facts.confidence,
            },
        )
    }

    fn settle(
        at: Millis,
        actual_s: i64,
        away_s: i64,
        c: Confidence,
        o: Outcome,
        tier: Tier,
    ) -> Event {
        settle_with(at, tier, RestFacts::away(o, actual_s, away_s, c))
    }

    #[test]
    fn work_accrues_debt_at_one_sixtieth() {
        let p = LedgerPolicy::default();
        let clock = VirtualClock::new(T0 + 30 * MIN);
        let bal = reduce(&work(T0, 30 * 60, "s1"), &p, &clock);
        assert_eq!(bal.work_s, 30 * 60);
        assert_eq!(bal.debt_s, 30); // 1800 / 60
        assert_eq!(bal.max_work_streak_s, 30 * 60);
        assert_eq!(bal.unrested_s, 30 * 60);
    }

    #[test]
    fn away_rest_clears_debt() {
        let p = LedgerPolicy::default();
        let mut ev = work(T0, 30 * 60, "s1");
        ev.extend(rest(T0 + 30 * MIN, 90, "b1"));
        ev.push(settle(
            T0 + 30 * MIN + 90 * SEC,
            90,
            90,
            Confidence::High,
            Outcome::Done,
            Tier::Short,
        ));
        let clock = VirtualClock::new(T0 + 30 * MIN + 90 * SEC);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.debt_s, 0);
        assert_eq!(bal.credited_s, 90);
        assert_eq!(bal.taken, 1);
        assert_eq!(bal.unrested_s, 0);
        assert!(bal.last_effective_rest_at_ms.is_some());
    }

    #[test]
    fn typing_through_a_micro_break_earns_zero_credit() {
        // 裁定 §2 的核心用例：覆盖层挂着、人一直在打字 → away=0 idle=0 → 0 信用、债不清。
        let p = LedgerPolicy::default();
        let mut ev = work(T0, 30 * 60, "s1");
        ev.push(settle_with(
            T0 + 30 * MIN,
            Tier::Micro,
            RestFacts {
                outcome: Outcome::Done,
                actual_s: 30,
                away_s: 0,
                idle_s: 0,
                confidence: Confidence::High,
            },
        ));
        let clock = VirtualClock::new(T0 + 30 * MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.credited_s, 0, "没证据就没有信用");
        assert_eq!(bal.debt_s, 30, "债一分没清");
        assert_eq!(bal.taken, 1, "但从'完成'计数看它确实走完了流程");
        assert_eq!(bal.unrested_s, 30 * 60, "连续未有效休息的时长继续累积");
        assert!(bal.last_effective_rest_at_ms.is_none());
    }

    #[test]
    fn idle_evidence_earns_partial_credit_on_short_tier() {
        // 在工位看视频 / 靠着不动：idle 拿部分信用（medium 比例），不是判假。
        let p = LedgerPolicy::default();
        let tp = p.tiers.short;
        let facts = RestFacts {
            outcome: Outcome::Done,
            actual_s: 90,
            away_s: 0,
            idle_s: 60,
            confidence: Confidence::High,
        };
        assert_eq!(credit_for(&tp, facts, &p), 30, "60 × 1/2");
    }

    #[test]
    fn long_tier_ignores_idle_evidence() {
        // 长层的义务就是离席：idle 再久也不算。
        let p = LedgerPolicy::default();
        let tp = p.tiers.long;
        let facts = RestFacts {
            outcome: Outcome::Done,
            actual_s: 300,
            away_s: 0,
            idle_s: 300,
            confidence: Confidence::High,
        };
        assert_eq!(credit_for(&tp, facts, &p), 0);
    }

    #[test]
    fn credit_never_exceeds_high_confidence_time() {
        // 裁定 b：两个证据叠加不能超过"全是高置信度时间"的上限。
        let p = LedgerPolicy::default();
        let tp = p.tiers.short;
        let facts = RestFacts {
            outcome: Outcome::Done,
            actual_s: 300,
            away_s: 300,
            idle_s: 300,
            confidence: Confidence::High,
        };
        assert_eq!(
            credit_for(&tp, facts, &p),
            300,
            "离席 300 + idle 150 会被饱和到 300，而不是 450"
        );
    }

    #[test]
    fn away_and_idle_do_not_stack() {
        // 锁屏 60 秒：这 60 秒当然也满足"输入已停"，但 idle 项的贡献必须是 0。
        let p = LedgerPolicy::default();
        let tp = p.tiers.short;
        let facts = RestFacts {
            outcome: Outcome::Done,
            actual_s: 60,
            away_s: 60,
            idle_s: 60,
            confidence: Confidence::High,
        };
        assert_eq!(
            credit_for(&tp, facts, &p),
            60,
            "一条 60 秒的离席只该拿到 60 秒信用"
        );
    }

    #[test]
    fn unrested_resets_at_session_boundary() {
        // 会话结束（输入停了 ≥ session_gap）→ unrested 归零，第二段重新开始计。
        let p = LedgerPolicy::default();
        let mut ev = work(T0, 0, "s1"); // 只写 WorkStarted
        ev.clear();
        ev.push(Event::new(
            T0,
            EventKind::WorkStarted {
                session_id: "s1".into(),
            },
        ));
        ev.extend(work(T0, 60 * 60, "s1"));
        ev.push(Event::new(
            T0 + 61 * 60,
            EventKind::SessionClosed {
                session_id: "s1".into(),
                after_idle_s: 30 * 60,
            },
        ));
        ev.extend(work(T0 + 90 * MIN, 10 * 60, "s2"));
        let clock = VirtualClock::new(T0 + 100 * MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.unrested_s, 10 * 60, "会话边界之后重新开始计");
        assert_eq!(bal.work_s, 70 * 60, "工作统计照旧");
    }

    #[test]
    fn downranked_away_is_halved() {
        let p = LedgerPolicy::default();
        let tp = p.tiers.long;
        let high = RestFacts::away(Outcome::Done, 300, 300, Confidence::High);
        let medium = RestFacts::away(Outcome::Done, 300, 300, Confidence::Medium);
        assert_eq!(credit_for(&tp, high, &p), 300);
        assert_eq!(
            credit_for(&tp, medium, &p),
            150,
            "音乐在放等 downrank 信号只降不否决"
        );
    }

    #[test]
    fn skipped_rest_is_always_zero_credit() {
        let p = LedgerPolicy::default();
        let facts = RestFacts {
            outcome: Outcome::Skipped,
            actual_s: 300,
            away_s: 300,
            idle_s: 300,
            confidence: Confidence::High,
        };
        for tier in [p.tiers.micro, p.tiers.short, p.tiers.long] {
            assert_eq!(credit_for(&tier, facts, &p), 0);
        }
    }

    #[test]
    fn skipping_never_touches_debt_or_unrested() {
        let p = LedgerPolicy::default();
        let mut ev = work(T0, 30 * 60, "s1");
        ev.push(Event::break_skipped_user(T0 + 30 * MIN, "b1", Tier::Short, "开会").unwrap());
        let clock = VirtualClock::new(T0 + 30 * MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.debt_s, 30, "跳过不清债");
        assert_eq!(bal.unrested_s, 30 * 60, "跳过也不清 unrested");
        assert_eq!(bal.skipped, 1);
        assert_eq!(bal.skip_streak, 1);
    }

    #[test]
    fn closing_ui_leaves_no_event_and_no_repayment() {
        // A2 的结构性证明：进程被杀 = 没有 settle 事件 = 债一点没动。
        let p = LedgerPolicy::default();
        let ev = work(T0, 60 * 60, "s1"); // 只写下了工作
        let clock = VirtualClock::new(T0 + 60 * MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.debt_s, 60);
        assert_eq!(bal.credited_s, 0);
        assert_eq!(bal.unrested_s, 60 * 60);
    }

    #[test]
    fn unrested_only_resets_on_effective_rest() {
        let p = LedgerPolicy::default();
        // 工作 60 分钟 → 一次"零信用完成"（打字穿过）→ 再工作 10 分钟
        let mut ev = work(T0, 60 * 60, "s1");
        ev.push(settle_with(
            T0 + 60 * MIN,
            Tier::Micro,
            RestFacts {
                outcome: Outcome::Done,
                actual_s: 30,
                away_s: 0,
                idle_s: 0,
                confidence: Confidence::High,
            },
        ));
        // 结算后接着工作 10 分钟（第二段）
        ev.extend(work(T0 + 60 * MIN, 10 * 60, "s2"));
        let clock = VirtualClock::new(T0 + 70 * MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(
            bal.unrested_s,
            70 * 60,
            "零信用完成不清 unrested，工作继续累积"
        );

        // 再来一次真·离席的休息：unrested 归零。
        let mut ev2 = ev.clone();
        ev2.push(settle(
            T0 + 70 * MIN,
            90,
            90,
            Confidence::High,
            Outcome::Done,
            Tier::Short,
        ));
        let bal2 = reduce(&ev2, &p, &VirtualClock::new(T0 + 70 * MIN));
        assert_eq!(bal2.unrested_s, 0);
    }

    #[test]
    fn debt_cap_aligns_with_one_long_break() {
        // 这一条只验证债的上限，所以把"单个工作区间"的上限抬到测试跨度之外，
        // 否则先被 `max_work_span_s` 截断，测的就不是 debt_cap 了。
        let p = LedgerPolicy {
            max_work_span_s: 200 * 3600,
            ..LedgerPolicy::default()
        };
        assert_eq!(p.debt_cap_s, 5 * 60, "上限 = 一次长休息能还清的量");
        let clock = VirtualClock::new(T0 + 100 * HOUR);
        let bal = reduce(&work(T0, 100 * HOUR / 1000, "s1"), &p, &clock);
        assert_eq!(bal.debt_s, p.debt_cap_s, "债有上限，再糟也只欠一次长休息");
    }

    #[test]
    fn a_stale_open_interval_cannot_accrue_days_of_work() {
        // 现场：09-10 写了 WorkStarted，进程被杀；11-04 重启又写了一次 WorkStarted。
        // 没有这条上限，两段之间 55 天会被整段记成工作（实测 unrested = 1315 小时）。
        let p = LedgerPolicy::default();
        let mut ev = work(T0, 0, "s1");
        ev.extend(work(T0 + 55 * DAY, 0, "s1"));
        let clock = VirtualClock::new(T0 + 55 * DAY + MIN);
        let bal = reduce(&ev, &p, &clock);
        assert!(
            bal.unrested_s <= p.max_work_span_s + 60,
            "最多记一个区间的上限：{}",
            bal.unrested_s
        );
        assert!(
            bal.max_work_streak_s <= p.max_work_span_s,
            "最长连续段同样被截断：{}",
            bal.max_work_streak_s
        );
    }

    #[test]
    fn new_day_resets_daily_counters_and_optionally_debt() {
        let p = LedgerPolicy {
            utc_offset_min: 0,
            ..LedgerPolicy::default()
        };
        let day2 = T0 + DAY + MIN;
        let mut ev = work(T0, 30 * 60, "s1");
        ev.push(settle(
            T0 + 30 * MIN,
            90,
            90,
            Confidence::High,
            Outcome::Done,
            Tier::Short,
        ));
        ev.extend(work(day2, 10 * 60, "s2"));
        let clock = VirtualClock::new(day2 + 10 * MIN);
        let bal = reduce(&ev, &p, &clock);
        assert!(bal.debt_s > 0, "第二天照常累积");
        assert_eq!(bal.taken, 0, "跨天后当天计数清零");

        let p2 = LedgerPolicy {
            carry_over: false,
            ..p
        };
        let bal2 = reduce(&ev, &p2, &clock);
        assert_eq!(
            bal2.debt_s, 10,
            "不结转时跨天清债（只剩当天新累积的 600/60）"
        );
    }

    #[test]
    fn effective_rest_splits_the_work_streak() {
        let p = LedgerPolicy::default();
        // 工作 60 分钟 → 微休息（离席 30s，信用 30 ≥ min_credit 12）→ 再工作 20 分钟
        let mut ev = work(T0, 60 * 60, "s1");
        ev.extend(rest(T0 + 60 * MIN, 30, "b1"));
        ev.push(settle(
            T0 + 60 * MIN + 30 * SEC,
            30,
            30,
            Confidence::High,
            Outcome::Done,
            Tier::Short,
        ));
        let clock = VirtualClock::new(T0 + 80 * MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.max_work_streak_s, 60 * 60, "有效休息打断连续段");
    }

    #[test]
    fn micro_rest_does_not_split_the_work_streak() {
        // 微休息只压暗屏幕，人还在工位。若它清零 current_streak，
        // short/long 的 work_continuous 永远达不到。
        let p = LedgerPolicy::default();
        let mut ev = vec![Event::new(
            T0,
            EventKind::WorkStarted {
                session_id: "s1".into(),
            },
        )];
        ev.extend(rest(T0 + 60 * MIN, 30, "b1"));
        ev.push(settle(
            T0 + 60 * MIN + 30 * SEC,
            30,
            30,
            Confidence::High,
            Outcome::Done,
            Tier::Micro,
        ));
        let clock = VirtualClock::new(T0 + 80 * MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.current_streak_s, 80 * 60, "微休息不清零连续段");
        assert_eq!(
            bal.unrested_s,
            19 * 60 + 30,
            "unrested 仍然被有效微休息清零"
        );
    }

    #[test]
    fn settlement_sees_the_debt_accrued_up_to_that_moment() {
        // 工作一直开着，第 30 分钟结算一次 90 秒的短休息，之后又工作到第 50 分钟。
        // 期望：还款发生在债已经存在之后（30 秒被抵掉），随后 18.5 分钟继续累积。
        // 如果实现是"最后一次性算工作债"，这里会得到 50 而不是 18。
        let p = LedgerPolicy::default();
        let mut ev = vec![Event::new(
            T0,
            EventKind::WorkStarted {
                session_id: "s1".into(),
            },
        )];
        ev.extend(rest(T0 + 30 * MIN, 90, "b1"));
        ev.push(settle(
            T0 + 30 * MIN + 90 * SEC,
            90,
            90,
            Confidence::High,
            Outcome::Done,
            Tier::Short,
        ));
        let clock = VirtualClock::new(T0 + 50 * MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.debt_s, 18, "30 分钟的债被推平，之后 18.5 分钟继续累积");
        assert_eq!(bal.work_s, 48 * 60 + 30, "休息的 90 秒不算工作");
    }

    fn away_obs(from: Millis, secs: i64, away_s: i64, idle_s: i64, c: Confidence) -> Event {
        Event::new(
            from,
            EventKind::AwayObserved {
                occurrence_id: format!("o{from}"),
                from_ms: from,
                to_ms: from + secs * SEC,
                away_s,
                idle_s,
                confidence: c,
                source: "session_locked".into(),
                strong: true,
            },
        )
    }

    #[test]
    fn self_initiated_away_repays_debt() {
        // 午休 40 分钟（锁屏走开）：不是计划内的休息，但证据是真的 → 照还。
        let p = LedgerPolicy::default();
        let mut ev = work(T0, 3 * 60 * 60, "s1");
        ev.push(away_obs(
            T0 + 3 * HOUR,
            40 * 60,
            40 * 60,
            0,
            Confidence::High,
        ));
        let clock = VirtualClock::new(T0 + 3 * HOUR + 40 * MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.credited_s, 40 * 60, "自发离席按同一套证据比例记信用");
        assert_eq!(bal.debt_s, 0, "债被还清");
        assert_eq!(
            bal.unrested_s, 0,
            "40 分钟 ≥ self_initiated_min_credit(4m) → 清零"
        );
        assert_eq!(bal.self_initiated, 1);
    }

    /// 弱证据：屏幕亮着但人没动（很可能在盯着屏幕读文档）。
    fn weak_obs(from: Millis, idle_s: i64) -> Event {
        Event::new(
            from,
            EventKind::AwayObserved {
                occurrence_id: format!("w{from}"),
                from_ms: from,
                to_ms: from + idle_s * SEC,
                away_s: 0,
                idle_s,
                confidence: Confidence::High,
                source: "idle".into(),
                strong: false,
            },
        )
    }

    #[test]
    fn idle_at_desk_repays_debt_but_does_not_reset_the_streak() {
        let p = LedgerPolicy::default();
        let mut ev = work(T0, 3 * 60 * 60, "s1");
        // 在工位静止 10 分钟（屏幕亮着）
        ev.push(weak_obs(T0 + 3 * 60 * 60, 10 * 60));
        let clock = VirtualClock::new(T0 + 3 * 60 * 60 + 10 * 60);
        let bal = reduce(&ev, &p, &clock);
        assert!(bal.credited_s > 0, "弱证据照样还债：{}", bal.credited_s);
        assert_eq!(bal.debt_s, 0, "债被还掉");
        assert_eq!(
            bal.unrested_s,
            3 * 60 * 60,
            "但连续工作段不清零——人可能一直在读文档"
        );
        assert!(bal.last_effective_rest_at_ms.is_none());
    }

    #[test]
    fn a_reader_never_resets_the_work_streak() {
        // 典型开发者节奏：每 3 分钟里有 2 分钟在静止读文档，连续两小时。
        // 如果弱证据能清零，这个人永远收不到提醒——工具对主要用户失效。
        let p = LedgerPolicy::default();
        // 从 UTC 当天 00:10 起算，避免两小时的场景跨过零点（跨天会重置当天计数）
        let day = T0 + 7_000_000;
        let mut ev = vec![Event::new(
            day,
            EventKind::WorkStarted {
                session_id: "s1".into(),
            },
        )];
        for i in 0..40 {
            let at = day + (i * 3 + 2) * 60 * 1000;
            ev.push(weak_obs(at, 120));
        }
        let clock = VirtualClock::new(day + 120 * 60 * 1000);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.unrested_s, 2 * 60 * 60, "连续段单调上升，一次都没被清");
        assert!(
            bal.credited_s >= 40 * 60,
            "债被还了不少：{}",
            bal.credited_s
        );
        assert!(
            bal.debt_s <= 1,
            "债基本被还完（允许最后一分钟的新累积）：{}",
            bal.debt_s
        );
    }

    #[test]
    fn strong_evidence_still_resets_the_streak() {
        let p = LedgerPolicy::default();
        let mut ev = work(T0, 3 * 60 * 60, "s1");
        ev.push(away_obs(
            T0 + 3 * 60 * 60,
            10 * 60,
            10 * 60,
            0,
            Confidence::High,
        ));
        let clock = VirtualClock::new(T0 + 3 * 60 * 60 + 10 * 60);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.unrested_s, 0, "锁屏/显示器关闭是强证据，可以清零");
    }

    #[test]
    fn short_self_initiated_is_ignored() {
        let p = LedgerPolicy::default();
        let mut ev = work(T0, 3 * 60 * 60, "s1");
        ev.push(away_obs(T0 + 3 * HOUR, 60, 60, 0, Confidence::High)); // 1 分钟 < 2 分钟门槛
        let clock = VirtualClock::new(T0 + 3 * HOUR + MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.self_initiated, 0);
        assert_eq!(bal.credited_s, 0);
        assert_eq!(bal.debt_s, 180);
    }

    #[test]
    fn self_initiated_can_be_disabled() {
        let p = LedgerPolicy {
            credit_self_initiated: false,
            ..LedgerPolicy::default()
        };
        let mut ev = work(T0, 3 * 60 * 60, "s1");
        ev.push(away_obs(
            T0 + 3 * HOUR,
            40 * 60,
            40 * 60,
            0,
            Confidence::High,
        ));
        let clock = VirtualClock::new(T0 + 3 * HOUR + 40 * MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.credited_s, 0, "关掉开关就只记账不还债");
        assert_eq!(bal.debt_s, 180);
    }

    #[test]
    fn overlap_break_window_is_not_double_credited() {
        let p = LedgerPolicy::default();
        // 计划内休息在 [T0+3h, T0+3h+5m] 结算；随后的一条观测与之重叠 → 拒绝。
        let mut ev = work(T0, 3 * 60 * 60, "s1");
        ev.push(Event::new(
            T0 + 3 * HOUR,
            EventKind::BreakRestStarted {
                break_id: "b1".into(),
                tier: Tier::Long,
                planned_s: 300,
                min_s: 60,
            },
        ));
        ev.push(Event::new(
            T0 + 3 * HOUR + 5 * MIN,
            EventKind::BreakRestEnded {
                break_id: "b1".into(),
            },
        ));
        ev.push(settle(
            T0 + 3 * HOUR + 5 * MIN,
            300,
            300,
            Confidence::High,
            Outcome::Done,
            Tier::Long,
        ));
        ev.push(away_obs(
            T0 + 3 * HOUR + 2 * MIN,
            40 * 60,
            40 * 60,
            0,
            Confidence::High,
        ));
        let clock = VirtualClock::new(T0 + 3 * HOUR + 50 * MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.rejected_overlaps, 1, "重叠观测必须被拒");
        assert_eq!(bal.self_initiated, 0);
        assert_eq!(bal.credited_s, 300, "只算计划内那 300 秒");
    }

    #[test]
    fn session_closed_clears_nothing_but_unrested() {
        // §1a：会话结束是"人离开了"的事实，不是"休息达标"的裁定。
        let p = LedgerPolicy::default();
        let mut ev = work(T0, 3 * 60 * 60, "s1");
        ev.push(Event::new(
            T0 + 3 * HOUR + MIN,
            EventKind::SessionClosed {
                session_id: "s1".into(),
                after_idle_s: 30 * 60,
            },
        ));
        let clock = VirtualClock::new(T0 + 3 * HOUR + MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.unrested_s, 0, "会话边界清零 unrested");
        assert_eq!(bal.debt_s, 180, "但不产生信用、不清债");
        assert_eq!(bal.credited_s, 0);
        assert!(bal.last_effective_rest_at_ms.is_none());
    }

    #[test]
    fn quick_lock_does_not_reset_the_continuous_streak() {
        // §2 硬约束：长层绑定的字段只能在「有效休息」与「会话边界」上归零。
        // 锁屏 5 秒再解锁不能把 work_continuous 刷掉。
        let p = LedgerPolicy::default();
        let mut ev = vec![Event::new(
            T0,
            EventKind::WorkStarted {
                session_id: "s1".into(),
            },
        )];
        ev.push(Event::new(
            T0 + 30 * SEC,
            EventKind::WorkEnded {
                session_id: "s1".into(),
            },
        ));
        ev.push(Event::new(
            T0 + 35 * SEC,
            EventKind::WorkStarted {
                session_id: "s2".into(),
            },
        ));
        let clock = VirtualClock::new(T0 + 2 * HOUR);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(
            bal.current_streak_s,
            2 * HOUR / 1000,
            "快速锁屏不解锁连续段：计数器从最初那次开始"
        );
    }

    #[test]
    fn pending_work_is_counted_up_to_now() {
        // 只在开头写了一个 WorkStarted，reduce 时要算到 now。
        let p = LedgerPolicy::default();
        let ev = vec![Event::new(
            T0,
            EventKind::WorkStarted {
                session_id: "s".into(),
            },
        )];
        let clock = VirtualClock::new(T0 + 45 * MIN);
        let bal = reduce(&ev, &p, &clock);
        assert_eq!(bal.work_s, 45 * 60);
        assert_eq!(bal.debt_s, 45);
        assert_eq!(bal.unrested_s, 45 * 60);
    }

    #[test]
    fn reduce_is_deterministic_and_pure() {
        let p = LedgerPolicy::default();
        let mut ev = work(T0, 30 * 60, "s1");
        ev.push(Event::break_skipped_system(
            T0 + 30 * MIN,
            "b1",
            Tier::Short,
            SkipReason::Forced,
        ));
        let c1 = VirtualClock::new(T0 + 31 * MIN);
        let c2 = VirtualClock::new(T0 + 31 * MIN);
        assert_eq!(reduce(&ev, &p, &c1), reduce(&ev, &p, &c2));
    }
}

#[cfg(test)]
mod require_away_tests {
    use super::*;

    #[test]
    fn require_away_is_part_of_effective_rest() {
        let tp = TierPolicy {
            enforce: Enforce::Away,
            planned_s: 300,
            min_s: 60,
            require_away_s: 240,
            accepts_idle: false,
            min_credit_s: 100,
        };
        assert!(
            !is_effective_rest(&tp, 300, 200),
            "信用够但离席不够，不算有效休息"
        );
        assert!(is_effective_rest(&tp, 300, 240));
    }
}
