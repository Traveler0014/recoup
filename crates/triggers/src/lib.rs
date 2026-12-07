//! 触发器只提交开口。做功和写事件由外面的宿主完成。

use recoup_core::{Body, Lines, Presence, Rates, RepairChannel, Work};

pub const FILM: &str = "film";
pub const CRAMP: &str = "cramp";
pub const SILT: &str = "silt";
pub const STUCK: &str = "stuck";
pub const FRESH: &str = "fresh";
pub const PREPEE: &str = "prepee";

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

pub fn poll(
    body: &Body,
    presence: &Presence,
    now_ms: i64,
    prompts: &[PromptRecord],
    rates: &Rates,
    lines: &Lines,
    surface_open: bool,
) -> Option<Request> {
    // 人不在机器前时不放行。冷却从真正说出口才开始，回来之后仍过线还可以再说。
    if !presence.present() {
        return None;
    }
    let mut reqs = Vec::new();
    if lines.film_on {
        reqs.push(film(body, now_ms, prompts, rates, lines));
    }
    if lines.cramp_on {
        reqs.push(cramp(body, now_ms, prompts, rates, lines));
    }
    if lines.silt_on {
        reqs.push(silt(body, now_ms, prompts, rates, lines));
    }
    if lines.stuck_on {
        reqs.push(stuck(body, now_ms, prompts, rates, lines));
    }
    if lines.fresh_on {
        reqs.push(fresh(body, now_ms, prompts, lines));
    }
    if lines.prepee_on {
        reqs.push(prepee(body, now_ms, prompts, rates, lines));
    }
    let mut reqs: Vec<Request> = reqs.into_iter().flatten().collect();
    if surface_open {
        reqs.retain(|r| r.id == FRESH || r.id == PREPEE);
    }
    if presence.fullscreen {
        reqs.retain(|r| r.fullscreen == OnFullscreen::Allow);
    }
    reqs.sort_by(|a, b| b.urgency.cmp(&a.urgency).then(rank(a.id).cmp(&rank(b.id))));
    reqs.into_iter().next()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Ok,
    Dismiss,
    Sip,
    Cup,
}

pub struct Accepted {
    pub works: Vec<Work>,
    pub session: Session,
}

pub fn accept(
    mut session: Session,
    id: &str,
    choice: Choice,
    now_ms: i64,
    lines: &Lines,
) -> Accepted {
    if matches!(choice, Choice::Dismiss) {
        return Accepted {
            works: Vec::new(),
            session,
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
        (FRESH, Choice::Sip) => works.push(Work::Drink {
            micro_ml: lines.sip_micro_ml,
        }),
        (FRESH, Choice::Cup) | (FRESH, Choice::Ok) => works.push(Work::Drink {
            micro_ml: lines.cup_micro_ml,
        }),
        (PREPEE, Choice::Ok) => works.push(Work::Void),
        _ => {}
    }
    Accepted { works, session }
}

pub fn tray(action: Choice, lines: &Lines) -> Option<Work> {
    match action {
        Choice::Sip => Some(Work::Drink {
            micro_ml: lines.sip_micro_ml,
        }),
        Choice::Cup => Some(Work::Drink {
            micro_ml: lines.cup_micro_ml,
        }),
        Choice::Ok => Some(Work::Void),
        Choice::Dismiss => None,
    }
}

fn film(
    body: &Body,
    now: i64,
    prompts: &[PromptRecord],
    rates: &Rates,
    lines: &Lines,
) -> Option<Request> {
    let urgency = high(body.film, lines.film_line, rates.film_cap);
    speak(
        FILM,
        urgency,
        lines.film_cooldown_ms,
        now,
        prompts,
        Kind::Whisper,
        OnFullscreen::Allow,
        "视网膜快烧屏了，移开视线眨一分钟刷新",
    )
}

fn cramp(
    body: &Body,
    now: i64,
    prompts: &[PromptRecord],
    rates: &Rates,
    lines: &Lines,
) -> Option<Request> {
    let urgency = high(body.cramp, lines.cramp_line, rates.cramp_cap);
    let text = if body.silt >= lines.silt_line {
        "对焦环卡死了，人也坐坨了，离座晃两分钟，看远把两样一块儿松开。"
    } else {
        "对焦环卡死在近处了，看远处几分钟拧松上点润滑"
    };
    speak(
        CRAMP,
        urgency,
        lines.cramp_cooldown_ms,
        now,
        prompts,
        Kind::Settle,
        OnFullscreen::Hold,
        text,
    )
}

fn silt(
    body: &Body,
    now: i64,
    prompts: &[PromptRecord],
    rates: &Rates,
    lines: &Lines,
) -> Option<Request> {
    speak(
        SILT,
        high(body.silt, lines.silt_line, rates.silt_cap),
        lines.silt_cooldown_ms,
        now,
        prompts,
        Kind::Whisper,
        OnFullscreen::Allow,
        "人像外卖面一样坐坨了，坐着闭眼拌不开，起来走两步抖散",
    )
}

fn stuck(
    body: &Body,
    now: i64,
    prompts: &[PromptRecord],
    rates: &Rates,
    lines: &Lines,
) -> Option<Request> {
    speak(
        STUCK,
        high(body.stuck, lines.stuck_line, rates.stuck_cap),
        lines.stuck_cooldown_ms,
        now,
        prompts,
        Kind::Settle,
        OnFullscreen::Hold,
        "脑子后台挂满了，离开屏幕划掉几个",
    )
}

fn fresh(body: &Body, now: i64, prompts: &[PromptRecord], lines: &Lines) -> Option<Request> {
    let urgency = if body.fresh < lines.fresh_line {
        ((lines.fresh_line - body.fresh) as i128 * 1_000_000 / lines.fresh_line as i128) as i64
    } else {
        0
    };
    speak(
        FRESH,
        urgency,
        lines.fresh_cooldown_ms,
        now,
        prompts,
        Kind::Whisper,
        OnFullscreen::Allow,
        "壶里白水见底了，续一口，或者续一杯",
    )
}

fn prepee(
    body: &Body,
    now: i64,
    prompts: &[PromptRecord],
    rates: &Rates,
    lines: &Lines,
) -> Option<Request> {
    speak(
        PREPEE,
        high(body.prepee, lines.prepee_line, rates.prepee_cap),
        lines.prepee_cooldown_ms,
        now,
        prompts,
        Kind::Whisper,
        OnFullscreen::Allow,
        "泡好的茶攒够一壶了，一次倒掉",
    )
}

fn speak(
    id: &'static str,
    urgency: i64,
    cooldown_ms: i64,
    now: i64,
    prompts: &[PromptRecord],
    kind: Kind,
    fullscreen: OnFullscreen,
    text: &str,
) -> Option<Request> {
    if urgency <= 0 || cooling(id, now, cooldown_ms, prompts) {
        return None;
    }
    Some(Request {
        id,
        urgency,
        kind,
        text: text.to_string(),
        fullscreen,
    })
}

fn cooling(id: &str, now: i64, cooldown_ms: i64, prompts: &[PromptRecord]) -> bool {
    prompts
        .iter()
        .rev()
        .find(|p| p.trigger == id)
        .is_some_and(|p| now.saturating_sub(p.at_ms) < cooldown_ms)
}

fn high(value: i64, line: i64, cap: i64) -> i64 {
    if value <= line || cap <= line {
        0
    } else {
        ((value - line) as i128 * 1_000_000 / (cap - line) as i128) as i64
    }
}

fn rank(id: &str) -> u8 {
    match id {
        PREPEE => 0,
        FRESH => 1,
        SILT => 2,
        STUCK => 3,
        CRAMP => 4,
        _ => 5,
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
