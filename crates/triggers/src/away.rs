//! 点完成认的离席：提示出现到点击完成之间，最长的一段连续离席。

use recoup_core::{Event, EventKind, Presence};

pub fn longest_away_ms(events: &[Event], from_ms: i64, to_ms: i64, heartbeat_gap_ms: i64) -> i64 {
    if to_ms <= from_ms {
        return 0;
    }
    let mut order: Vec<usize> = (0..events.len())
        .filter(|&i| events[i].at_ms <= to_ms)
        .collect();
    order.sort_by(|&a, &b| events[a].at_ms.cmp(&events[b].at_ms).then(a.cmp(&b)));

    let mut presence = Presence::away_boot();
    let mut stopped = false;
    let mut cursor: Option<i64> = None;
    let mut segments: Vec<(i64, i64)> = Vec::new();

    for idx in order {
        let ev = &events[idx];
        if let Some(prev) = cursor {
            let dt = ev.at_ms.saturating_sub(prev);
            if dt > 0 && gap_is_away(stopped, dt, heartbeat_gap_ms, &presence) {
                segments.push((prev, ev.at_ms));
            }
        }
        apply(&mut presence, &mut stopped, ev);
        cursor = Some(ev.at_ms);
    }
    if let Some(prev) = cursor {
        let dt = to_ms.saturating_sub(prev);
        if dt > 0 && gap_is_away(stopped, dt, heartbeat_gap_ms, &presence) {
            segments.push((prev, to_ms));
        }
    }
    clip_longest(&segments, from_ms, to_ms)
}

fn gap_is_away(stopped: bool, dt: i64, heartbeat_gap_ms: i64, presence: &Presence) -> bool {
    stopped || dt > heartbeat_gap_ms || !presence.present()
}

fn apply(presence: &mut Presence, stopped: &mut bool, ev: &Event) {
    match &ev.kind {
        EventKind::Presence(next) => *presence = *next,
        EventKind::ProcessStopped => {
            *stopped = true;
            presence.away = true;
            presence.screen_on = false;
            presence.active_input = false;
        }
        EventKind::ProcessStarted => *stopped = false,
        _ => {}
    }
}

fn clip_longest(segments: &[(i64, i64)], from_ms: i64, to_ms: i64) -> i64 {
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for &(start, end) in segments {
        let start = start.max(from_ms);
        let end = end.min(to_ms);
        if end <= start {
            continue;
        }
        if let Some(last) = merged.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        merged.push((start, end));
    }
    merged
        .into_iter()
        .map(|(start, end)| end.saturating_sub(start))
        .max()
        .unwrap_or(0)
}
