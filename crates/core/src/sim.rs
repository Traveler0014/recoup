//! 演进和做功。一段区间只走上升、离开恢复或修复恢复中的一条。
//!
//! 时间以毫秒存储。速率是每秒多少个毫单位。同一组整数输入得到同一个结果。

use crate::body::{Body, Channel, Pulse, Reason};
use crate::config::Rates;
use crate::event::RepairChannel;
use crate::sample::Presence;

pub struct Evolved {
    pub body: Body,
    pub away_run_ms: i64,
    pub pulses: Vec<Pulse>,
}

pub fn evolve(
    body: &Body,
    presence: &Presence,
    dt_ms: i64,
    away_run_ms: i64,
    rates: &Rates,
    at_ms: i64,
) -> Evolved {
    if dt_ms <= 0 {
        return Evolved {
            body: *body,
            away_run_ms,
            pulses: Vec::new(),
        };
    }
    if presence.present() {
        let (body, pulses) = evolve_present(body, presence, dt_ms, rates, at_ms);
        Evolved {
            body,
            away_run_ms: 0,
            pulses,
        }
    } else {
        evolve_away(body, dt_ms, away_run_ms, rates, at_ms)
    }
}

fn evolve_present(
    body: &Body,
    presence: &Presence,
    dt_ms: i64,
    rates: &Rates,
    at_ms: i64,
) -> (Body, Vec<Pulse>) {
    let mut next = *body;
    let mut pulses = Vec::new();

    let film_add = film_rise(presence, dt_ms, rates);
    apply_fatigue(
        &mut next.film,
        rates.film_cap,
        body.repair_film && !presence.active_input,
        film_add,
        scale(rates.film_repair_per_s, dt_ms),
        Channel::Film,
        at_ms,
        &mut pulses,
    );
    apply_fatigue(
        &mut next.cramp,
        rates.cramp_cap,
        body.repair_cramp && !presence.active_input,
        scale(rates.cramp_rise_per_s, dt_ms),
        scale(rates.cramp_repair_per_s, dt_ms),
        Channel::Cramp,
        at_ms,
        &mut pulses,
    );
    let mut silt_add = scale(rates.silt_rise_per_s, dt_ms);
    if presence.active_input {
        silt_add = silt_add.saturating_add(scale(rates.silt_input_extra_per_s, dt_ms));
    }
    apply_fatigue(
        &mut next.silt,
        rates.silt_cap,
        false,
        silt_add,
        0,
        Channel::Silt,
        at_ms,
        &mut pulses,
    );
    apply_fatigue(
        &mut next.stuck,
        rates.stuck_cap,
        body.repair_stuck && !presence.active_input,
        if presence.active_input {
            scale(rates.stuck_rise_per_s, dt_ms)
        } else {
            0
        },
        scale(rates.stuck_repair_per_s, dt_ms),
        Channel::Stuck,
        at_ms,
        &mut pulses,
    );
    apply_water(
        &mut next,
        scale(rates.metab_present_per_s, dt_ms),
        scale(rates.sweat_present_per_s, dt_ms),
        rates,
        at_ms,
        &mut pulses,
        false,
    );
    (next, pulses)
}

fn evolve_away(body: &Body, dt_ms: i64, away_run_ms: i64, rates: &Rates, at_ms: i64) -> Evolved {
    let mut next = *body;
    next.clear_repair();
    let mut pulses = Vec::new();
    fall_away(
        &mut next.film,
        scale(rates.film_away_per_s, dt_ms),
        Channel::Film,
        at_ms,
        &mut pulses,
    );
    fall_away(
        &mut next.cramp,
        scale(rates.cramp_away_per_s, dt_ms),
        Channel::Cramp,
        at_ms,
        &mut pulses,
    );
    fall_away(
        &mut next.silt,
        scale(rates.silt_away_per_s, dt_ms),
        Channel::Silt,
        at_ms,
        &mut pulses,
    );
    fall_away(
        &mut next.stuck,
        scale(rates.stuck_away_per_s, dt_ms),
        Channel::Stuck,
        at_ms,
        &mut pulses,
    );

    let new_run = away_run_ms.saturating_add(dt_ms);
    if away_run_ms >= rates.water_reset_ms {
        // 已经回到初值，这次离开结束前水循环停住。
    } else if new_run >= rates.water_reset_ms {
        let prefix = rates.water_reset_ms - away_run_ms;
        apply_water(
            &mut next,
            scale(rates.metab_away_per_s, prefix),
            scale(rates.sweat_away_per_s, prefix),
            rates,
            at_ms,
            &mut Vec::new(),
            false,
        );
        snap_water(&mut next, rates, at_ms, &mut pulses);
    } else {
        apply_water(
            &mut next,
            scale(rates.metab_away_per_s, dt_ms),
            scale(rates.sweat_away_per_s, dt_ms),
            rates,
            at_ms,
            &mut pulses,
            false,
        );
    }
    Evolved {
        body: next,
        away_run_ms: new_run,
        pulses,
    }
}

fn film_rise(presence: &Presence, dt_ms: i64, rates: &Rates) -> i64 {
    let mut add = scale(rates.film_rise_per_s, dt_ms);
    if presence.active_input {
        add = mul_div(add, rates.film_input_mul_num, rates.film_input_mul_den);
    }
    if presence.fullscreen {
        add = mul_div(add, rates.film_fs_mul_num, rates.film_fs_mul_den);
    }
    add
}

fn apply_fatigue(
    slot: &mut i64,
    cap: i64,
    repairing: bool,
    rise: i64,
    repair: i64,
    channel: Channel,
    at_ms: i64,
    pulses: &mut Vec<Pulse>,
) {
    let before = *slot;
    if repairing {
        *slot = before.saturating_sub(repair).max(0);
        push(pulses, at_ms, channel, before, *slot, Reason::Repair);
    } else {
        *slot = before.saturating_add(rise).min(cap).max(0);
        push(pulses, at_ms, channel, before, *slot, Reason::Rise);
    }
}

fn fall_away(slot: &mut i64, sub: i64, channel: Channel, at_ms: i64, pulses: &mut Vec<Pulse>) {
    let before = *slot;
    *slot = before.saturating_sub(sub).max(0);
    push(pulses, at_ms, channel, before, *slot, Reason::Away);
}

fn apply_water(
    body: &mut Body,
    metab: i64,
    sweat: i64,
    rates: &Rates,
    at_ms: i64,
    pulses: &mut Vec<Pulse>,
    _away: bool,
) {
    if body.fresh <= 0 {
        return;
    }
    let moved = metab.min(body.fresh);
    if moved > 0 {
        let before_fresh = body.fresh;
        let before_tea = body.prepee;
        body.fresh -= moved;
        let room = rates.prepee_cap.saturating_sub(body.prepee);
        body.prepee += moved.min(room);
        push(
            pulses,
            at_ms,
            Channel::Fresh,
            before_fresh,
            body.fresh,
            Reason::Metab,
        );
        push(
            pulses,
            at_ms,
            Channel::Prepee,
            before_tea,
            body.prepee,
            Reason::Metab,
        );
    }
    let sweat = sweat.min(body.fresh);
    if sweat > 0 {
        let before = body.fresh;
        body.fresh -= sweat;
        push(
            pulses,
            at_ms,
            Channel::Fresh,
            before,
            body.fresh,
            Reason::Sweat,
        );
    }
}

fn snap_water(body: &mut Body, rates: &Rates, at_ms: i64, pulses: &mut Vec<Pulse>) {
    let before_fresh = body.fresh;
    let before_tea = body.prepee;
    body.fresh = rates.fresh_initial;
    body.prepee = 0;
    push(
        pulses,
        at_ms,
        Channel::Fresh,
        before_fresh,
        body.fresh,
        Reason::WaterReset,
    );
    push(
        pulses,
        at_ms,
        Channel::Prepee,
        before_tea,
        body.prepee,
        Reason::WaterReset,
    );
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Work {
    Drink {
        micro_ml: i64,
    },
    Void,
    Repair {
        channel: RepairChannel,
        on: bool,
    },
    /// 把一项疲劳立刻降低 `amount` 毫点，到 0 为止。不和上升、离开、修复放进同一段演进。
    Ease {
        channel: Channel,
        amount: i64,
    },
}

pub struct Acted {
    pub body: Body,
    /// `Void` 在茶已经是 0 时不产生事件。
    pub voided_micro_ml: Option<i64>,
    pub pulses: Vec<Pulse>,
}

pub fn act(body: &Body, work: Work, rates: &Rates, at_ms: i64) -> Acted {
    let mut next = *body;
    let mut pulses = Vec::new();
    let mut voided = None;
    match work {
        Work::Drink { micro_ml } => {
            let room = rates.fresh_cap.saturating_sub(next.fresh);
            let kept = micro_ml.max(0).min(room);
            if kept > 0 {
                let before = next.fresh;
                next.fresh += kept;
                push(
                    &mut pulses,
                    at_ms,
                    Channel::Fresh,
                    before,
                    next.fresh,
                    Reason::Drink,
                );
            }
        }
        Work::Void => {
            if next.prepee > 0 {
                let before = next.prepee;
                voided = Some(before);
                next.prepee = 0;
                push(&mut pulses, at_ms, Channel::Prepee, before, 0, Reason::Void);
            }
        }
        Work::Repair { channel, on } => match channel {
            RepairChannel::Film => next.repair_film = on,
            RepairChannel::Cramp => next.repair_cramp = on,
            RepairChannel::Stuck => next.repair_stuck = on,
        },
        Work::Ease { channel, amount } => {
            if let Some(slot) = fatigue_slot(&mut next, channel) {
                let before = *slot;
                *slot = before.saturating_sub(amount.max(0)).max(0);
                push(&mut pulses, at_ms, channel, before, *slot, Reason::Ease);
            }
        }
    }
    Acted {
        body: next,
        voided_micro_ml: voided,
        pulses,
    }
}

fn fatigue_slot(body: &mut Body, channel: Channel) -> Option<&mut i64> {
    match channel {
        Channel::Film => Some(&mut body.film),
        Channel::Cramp => Some(&mut body.cramp),
        Channel::Silt => Some(&mut body.silt),
        Channel::Stuck => Some(&mut body.stuck),
        Channel::Fresh | Channel::Prepee => None,
    }
}

fn push(
    pulses: &mut Vec<Pulse>,
    at_ms: i64,
    channel: Channel,
    before: i64,
    after: i64,
    reason: Reason,
) {
    if before != after {
        pulses.push(Pulse {
            at_ms,
            channel,
            before,
            after,
            reason,
        });
    }
}

fn scale(per_s: i64, dt_ms: i64) -> i64 {
    if per_s <= 0 || dt_ms <= 0 {
        return 0;
    }
    let v = per_s as i128 * dt_ms as i128 / 1_000;
    v.clamp(0, i64::MAX as i128) as i64
}

fn mul_div(value: i64, num: i64, den: i64) -> i64 {
    if den <= 0 || value <= 0 || num <= 0 {
        return 0;
    }
    let v = value as i128 * num as i128 / den as i128;
    v.clamp(0, i64::MAX as i128) as i64
}
