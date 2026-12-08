//! 五个插件按注册顺序链式遍历。做功和写事件由外面的宿主完成。

mod away;
mod chain;
mod plugin;

use recoup_core::{Body, Channel, Event, Lines, Presence, Rates, RepairChannel, Work};

pub use away::longest_away_ms;

pub const FILM: &str = "film";
pub const CRAMP: &str = "cramp";
pub const POSTURE: &str = "posture";
pub const STUCK: &str = "stuck";
pub const WATER: &str = "water";

pub const ORDER: [&str; 5] = [FILM, CRAMP, POSTURE, STUCK, WATER];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Whisper,
    Settle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnFullscreen {
    Hold,
    Allow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: &'static str,
    pub urgency: i64,
    pub kind: Kind,
    pub text: String,
    pub fullscreen: OnFullscreen,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptRecord {
    pub at_ms: i64,
    pub trigger: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EaseItem {
    pub channel: Channel,
    pub amount: i64,
}

/// 这一拍转交给下一家的那一份。宿主不解释里面有什么。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effect {
    pub ease: Vec<EaseItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// 这一拍由这家做完。带了开口且放行槽还空，这一句进槽。效果不往下送。
    Handle {
        opening: Option<Request>,
        done: Vec<EaseItem>,
        effect: Option<Effect>,
    },
    /// 不占放行槽。效果换成这家附上的那一份，没有就是空。
    Pass { effect: Option<Effect> },
    /// 先按自己处理占槽，再把效果交给下一家。链不停。
    Both {
        opening: Option<Request>,
        done: Vec<EaseItem>,
        effect: Option<Effect>,
    },
}

impl Reply {
    pub fn kind(&self) -> ReplyKind {
        match self {
            Reply::Handle { .. } => ReplyKind::Handle,
            Reply::Pass { .. } => ReplyKind::Pass,
            Reply::Both { .. } => ReplyKind::Both,
        }
    }

    pub fn carried_opening(&self) -> bool {
        match self {
            Reply::Handle { opening, .. } | Reply::Both { opening, .. } => opening.is_some(),
            Reply::Pass { .. } => false,
        }
    }

    fn own_ease(&self) -> &[EaseItem] {
        match self {
            Reply::Handle { done, .. } | Reply::Both { done, .. } => done,
            Reply::Pass { .. } => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyKind {
    Handle,
    Pass,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trace {
    pub id: &'static str,
    pub kind: ReplyKind,
    pub carried_opening: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopAt {
    Plugin(&'static str),
    End,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalkOut {
    pub opening: Option<Request>,
    pub stop: StopAt,
    pub trace: Vec<Trace>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompleteOut {
    pub works: Vec<Work>,
    pub trace: Vec<Trace>,
    pub stop: StopAt,
    pub asked: bool,
}

impl CompleteOut {
    fn not_asked() -> Self {
        Self {
            works: Vec::new(),
            trace: Vec::new(),
            stop: StopAt::End,
            asked: false,
        }
    }
}

pub struct TickCtx<'a> {
    pub body: &'a Body,
    pub presence: &'a Presence,
    pub session: &'a Session,
    pub now_ms: i64,
    pub prompts: &'a [PromptRecord],
    pub rates: &'a Rates,
    pub lines: &'a Lines,
    pub upstream: Option<&'a Effect>,
}

pub struct CompleteCtx<'a> {
    pub lines: &'a Lines,
    pub upstream: Option<&'a Effect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seat {
    Sit,
    Stand,
}

impl Seat {
    pub fn flip(self) -> Self {
        match self {
            Seat::Sit => Seat::Stand,
            Seat::Stand => Seat::Sit,
        }
    }
}

/// 事件里出现过进程起来，坐站记成坐着。只有锁屏、熄屏或空闲离开时保持原边。
pub fn seat_after(events: &[Event], seat_before: Seat) -> Seat {
    if events
        .iter()
        .any(|ev| matches!(ev.kind, recoup_core::EventKind::ProcessStarted))
    {
        Seat::Sit
    } else {
        seat_before
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettleLog {
    pub at_ms: i64,
    pub trigger: String,
}

/// 拒绝 settle。不写事件，不消除疲劳，不加时。日志留在事件列表外面。
pub fn reject_settle(trigger: &str, at_ms: i64) -> SettleLog {
    SettleLog {
        at_ms,
        trigger: trigger.to_string(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Surface {
    pub channels: Vec<RepairChannel>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    pub surface: Option<Surface>,
    pub film_solo_since: Option<i64>,
    pub clear_input_since: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Maintenance {
    pub session: Session,
    pub repairs_off: Vec<RepairChannel>,
    pub close_surface: bool,
}

pub fn maintenance(
    mut session: Session,
    body: &Body,
    presence: &Presence,
    now_ms: i64,
    lines: &Lines,
) -> Maintenance {
    let mut off = Vec::new();
    let mut close_surface = false;

    if !presence.present() {
        if session.surface.take().is_some() {
            close_surface = true;
        }
        push_off(&mut off, RepairChannel::Film, body.repair_film);
        push_off(&mut off, RepairChannel::Cramp, body.repair_cramp);
        push_off(&mut off, RepairChannel::Stuck, body.repair_stuck);
        session.film_solo_since = None;
        session.clear_input_since = None;
        return Maintenance {
            session,
            repairs_off: off,
            close_surface,
        };
    }

    let solo = body.repair_film && !body.repair_cramp && session.surface.is_none();
    if solo {
        let since = session.film_solo_since.unwrap_or(now_ms);
        session.film_solo_since = Some(since);
        if presence.active_input || now_ms.saturating_sub(since) >= lines.film_repair_limit_ms {
            push_off(&mut off, RepairChannel::Film, true);
            session.film_solo_since = None;
        }
    } else {
        session.film_solo_since = None;
    }

    if let Some(surface) = session.surface.clone() {
        let ready = surface
            .channels
            .iter()
            .all(|ch| below_clear(body, *ch, lines));
        if ready && presence.active_input {
            let since = session.clear_input_since.unwrap_or(now_ms);
            session.clear_input_since = Some(since);
            if now_ms.saturating_sub(since) >= lines.dismiss_window_ms {
                close_surface = true;
                for ch in surface.channels {
                    push_off(&mut off, ch, true);
                }
                session.surface = None;
                session.clear_input_since = None;
            }
        } else {
            session.clear_input_since = None;
        }
    }

    Maintenance {
        session,
        repairs_off: off,
        close_surface,
    }
}

pub fn edge_clear(session: &Session, body: &Body, lines: &Lines) -> bool {
    session
        .surface
        .as_ref()
        .is_some_and(|s| s.channels.iter().all(|ch| below_clear(body, *ch, lines)))
}

pub fn enabled_ids(lines: &Lines) -> Vec<&'static str> {
    let mut ids = Vec::new();
    if lines.film_on {
        ids.push(FILM);
    }
    if lines.cramp_on {
        ids.push(CRAMP);
    }
    if lines.posture_on {
        ids.push(POSTURE);
    }
    if lines.stuck_on {
        ids.push(STUCK);
    }
    if lines.water_on {
        ids.push(WATER);
    }
    ids
}

pub fn walk(
    body: &Body,
    presence: &Presence,
    session: &Session,
    now_ms: i64,
    prompts: &[PromptRecord],
    rates: &Rates,
    lines: &Lines,
) -> WalkOut {
    let ids = enabled_ids(lines);
    walk_with(&ids, |id, upstream| {
        let own: Vec<PromptRecord> = prompts
            .iter()
            .filter(|p| p.trigger == id)
            .cloned()
            .collect();
        plugin::on_tick(
            id,
            &TickCtx {
                body,
                presence,
                session,
                now_ms,
                prompts: &own,
                rates,
                lines,
                upstream,
            },
        )
    })
}

/// 按给定返回走一遍。测试用它锁宿主，不经过五个插件自己的判断。
pub fn walk_with(
    ids: &[&'static str],
    step: impl FnMut(&'static str, Option<&Effect>) -> Reply,
) -> WalkOut {
    chain::drive(ids, step)
}

pub fn complete(
    events: &[Event],
    prompt: Option<&PromptRecord>,
    now_ms: i64,
    rates: &Rates,
    lines: &Lines,
) -> CompleteOut {
    let Some(prompt) = prompt else {
        return CompleteOut::not_asked();
    };
    let longest = longest_away_ms(events, prompt.at_ms, now_ms, rates.heartbeat_gap_ms);
    if longest < lines.away_complete_ms {
        return CompleteOut::not_asked();
    }
    complete_chain(&prompt.trigger, lines, |id, upstream| {
        plugin::on_complete(id, &CompleteCtx { lines, upstream })
    })
}

/// 离席已经达标之后，从写出这句的那一家问到后面的启用插件。
pub fn complete_chain(
    prompt_id: &str,
    lines: &Lines,
    mut step: impl FnMut(&'static str, Option<&Effect>) -> Reply,
) -> CompleteOut {
    let ids = queue_from(prompt_id, lines);
    let mut works = Vec::new();
    let walked = chain::drive(&ids, |id, upstream| {
        let reply = step(id, upstream);
        works.extend(reply.own_ease().iter().copied().map(|item| Work::Ease {
            channel: item.channel,
            amount: item.amount,
        }));
        reply
    });
    CompleteOut {
        works,
        trace: walked.trace,
        stop: walked.stop,
        asked: true,
    }
}

fn queue_from(prompt_id: &str, lines: &Lines) -> Vec<&'static str> {
    let Some(start) = ORDER.iter().position(|id| *id == prompt_id) else {
        return Vec::new();
    };
    let enabled = enabled_ids(lines);
    ORDER[start..]
        .iter()
        .copied()
        .filter(|id| enabled.iter().any(|on| on == id))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Ok,
    Dismiss,
    Sip,
    Cup,
    Void,
}

pub struct Accepted {
    pub works: Vec<Work>,
    pub session: Session,
    pub seat: Seat,
}

pub fn accept(
    mut session: Session,
    mut seat: Seat,
    id: &str,
    choice: Choice,
    now_ms: i64,
    lines: &Lines,
) -> Accepted {
    if matches!(choice, Choice::Dismiss) {
        return Accepted {
            works: Vec::new(),
            session,
            seat,
        };
    }
    let mut works = Vec::new();
    match (id, choice) {
        (FILM, Choice::Ok) => {
            works.push(Work::Repair {
                channel: RepairChannel::Film,
                on: true,
            });
            session.film_solo_since = Some(now_ms);
        }
        (CRAMP, Choice::Ok) => {
            works.push(Work::Repair {
                channel: RepairChannel::Cramp,
                on: true,
            });
            works.push(Work::Repair {
                channel: RepairChannel::Film,
                on: true,
            });
            session.surface = Some(Surface {
                channels: vec![RepairChannel::Cramp, RepairChannel::Film],
            });
            session.film_solo_since = None;
            session.clear_input_since = None;
        }
        (POSTURE, Choice::Ok) => {
            works.push(Work::Ease {
                channel: Channel::Silt,
                amount: lines.posture_ease,
            });
            seat = seat.flip();
        }
        (STUCK, Choice::Ok) => {
            works.push(Work::Repair {
                channel: RepairChannel::Stuck,
                on: true,
            });
            session.surface = Some(Surface {
                channels: vec![RepairChannel::Stuck],
            });
            session.clear_input_since = None;
        }
        (WATER, Choice::Sip) => works.push(Work::Drink {
            micro_ml: lines.sip_micro_ml,
        }),
        (WATER, Choice::Cup) => works.push(Work::Drink {
            micro_ml: lines.cup_micro_ml,
        }),
        (WATER, Choice::Void) => works.push(Work::Void),
        _ => {}
    }
    Accepted {
        works,
        session,
        seat,
    }
}

pub fn tray(action: Choice, lines: &Lines) -> Option<Work> {
    match action {
        Choice::Sip => Some(Work::Drink {
            micro_ml: lines.sip_micro_ml,
        }),
        Choice::Cup => Some(Work::Drink {
            micro_ml: lines.cup_micro_ml,
        }),
        Choice::Void => Some(Work::Void),
        Choice::Ok | Choice::Dismiss => None,
    }
}

fn below_clear(body: &Body, channel: RepairChannel, lines: &Lines) -> bool {
    match channel {
        RepairChannel::Film => body.film < lines.film_clear,
        RepairChannel::Cramp => body.cramp < lines.cramp_clear,
        RepairChannel::Stuck => body.stuck < lines.stuck_clear,
    }
}

fn push_off(off: &mut Vec<RepairChannel>, channel: RepairChannel, on: bool) {
    if on && !off.contains(&channel) {
        off.push(channel);
    }
}
