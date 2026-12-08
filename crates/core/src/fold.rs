//! 把事件按时间折成一个身体。

use crate::body::{Body, Pulse};
use crate::config::Rates;
use crate::event::{Event, EventKind};
use crate::sample::Presence;
use crate::sim::{act, evolve, Work};

pub struct Folded {
    pub body: Body,
    pub pulses: Vec<Pulse>,
}

pub fn fold(events: &[Event], rates: &Rates) -> Folded {
    let mut order: Vec<usize> = (0..events.len()).collect();
    order.sort_by(|&a, &b| events[a].at_ms.cmp(&events[b].at_ms).then(a.cmp(&b)));

    let mut body = Body::new(rates);
    let mut presence = Presence::away_boot();
    let mut away_run_ms = 0i64;
    let mut last: Option<i64> = None;
    let mut stopped = false;
    let mut pulses = Vec::new();

    for idx in order {
        let ev = &events[idx];
        if let Some(prev) = last {
            let dt = ev.at_ms.saturating_sub(prev);
            if dt > 0 {
                let fault = stopped || dt > rates.heartbeat_gap_ms;
                let mut gap_presence = presence;
                if fault {
                    gap_presence.away = true;
                    gap_presence.screen_on = false;
                    body.clear_repair();
                }
                let evolved = evolve(&body, &gap_presence, dt, away_run_ms, rates, ev.at_ms);
                body = evolved.body;
                away_run_ms = evolved.away_run_ms;
                pulses.extend(evolved.pulses);
            }
        }
        apply(
            &mut body,
            &mut presence,
            &mut away_run_ms,
            &mut stopped,
            ev,
            rates,
            &mut pulses,
        );
        last = Some(ev.at_ms);
    }

    Folded { body, pulses }
}

fn apply(
    body: &mut Body,
    presence: &mut Presence,
    away_run_ms: &mut i64,
    stopped: &mut bool,
    ev: &Event,
    rates: &Rates,
    pulses: &mut Vec<Pulse>,
) {
    match &ev.kind {
        EventKind::Presence(next) => {
            *presence = *next;
            if presence.present() {
                *away_run_ms = 0;
            } else {
                body.clear_repair();
            }
        }
        EventKind::Heartbeat => {}
        EventKind::ProcessStopped => {
            *stopped = true;
            body.clear_repair();
            presence.away = true;
            presence.screen_on = false;
            presence.active_input = false;
        }
        EventKind::ProcessStarted => {
            *stopped = false;
            body.clear_repair();
        }
        EventKind::Drank { micro_ml } => {
            let acted = act(
                body,
                Work::Drink {
                    micro_ml: *micro_ml,
                },
                rates,
                ev.at_ms,
            );
            *body = acted.body;
            pulses.extend(acted.pulses);
        }
        EventKind::Voided { .. } => {
            let acted = act(body, Work::Void, rates, ev.at_ms);
            *body = acted.body;
            pulses.extend(acted.pulses);
        }
        EventKind::RepairSet { channel, on } => {
            if presence.present() {
                let acted = act(
                    body,
                    Work::Repair {
                        channel: *channel,
                        on: *on,
                    },
                    rates,
                    ev.at_ms,
                );
                *body = acted.body;
            } else {
                body.clear_repair();
            }
        }
        EventKind::Prompted { .. } => {}
        EventKind::Eased { channel, amount } => {
            let acted = act(
                body,
                Work::Ease {
                    channel: *channel,
                    amount: *amount,
                },
                rates,
                ev.at_ms,
            );
            *body = acted.body;
            pulses.extend(acted.pulses);
        }
    }
}
