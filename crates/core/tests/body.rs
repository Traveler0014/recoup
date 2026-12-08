use recoup_core::{
    act, fold, load_str, presence_from, Body, Config, Event, EventKind, Presence, Rates, Sample,
    Work, MILLI,
};

fn present(active: bool) -> Presence {
    Presence {
        active_input: active,
        screen_on: true,
        locked: false,
        fullscreen: false,
        away: false,
    }
}

fn away() -> Presence {
    Presence {
        active_input: false,
        screen_on: false,
        locked: true,
        fullscreen: false,
        away: true,
    }
}

fn rates() -> Rates {
    let mut cfg = Config::builtin();
    cfg.rates.heartbeat_ms = 1_000;
    cfg.rates.heartbeat_gap_ms = 5_000;
    cfg.rates.metab_present_per_s = 1_000;
    cfg.rates.metab_away_per_s = 1_000;
    cfg.rates.sweat_present_per_s = 0;
    cfg.rates.sweat_away_per_s = 0;
    cfg.rates.film_away_per_s = 100;
    cfg.rates.cramp_away_per_s = 100;
    cfg.rates.silt_away_per_s = 100;
    cfg.rates.stuck_away_per_s = 100;
    cfg.rates
}

fn beat(events: &mut Vec<Event>, from: i64, to: i64, step: i64) {
    let mut t = from;
    while t < to {
        t = (t + step).min(to);
        events.push(Event::new(t, EventKind::Heartbeat));
    }
}

#[test]
fn fold_is_deterministic() {
    let rates = rates();
    let mut events = vec![Event::new(0, EventKind::Presence(present(true)))];
    beat(&mut events, 0, 3_000, 1_000);
    let a = fold(&events, &rates);
    let b = fold(&events, &rates);
    assert_eq!(a.body, b.body);
}

#[test]
fn metabolism_conserves_water_and_ignores_how_full() {
    let rates = rates();
    let mut low = vec![Event::new(0, EventKind::Presence(present(false)))];
    beat(&mut low, 0, 3_000, 1_000);
    let mut high = low.clone();
    high.insert(
        1,
        Event::new(
            0,
            EventKind::Drank {
                micro_ml: 100 * MILLI,
            },
        ),
    );
    let a = fold(&low, &rates).body;
    let b = fold(&high, &rates).body;
    assert_eq!(a.fresh + a.prepee, rates.fresh_initial);
    assert_eq!(b.fresh + b.prepee, rates.fresh_initial + 100 * MILLI);
    assert_eq!(a.prepee, b.prepee);
    assert_eq!(a.prepee, 3 * MILLI);
}

#[test]
fn drink_does_not_fill_tea_and_drops_overflow() {
    let rates = rates();
    let events = vec![Event::new(
        0,
        EventKind::Drank {
            micro_ml: 10_000 * MILLI,
        },
    )];
    let body = fold(&events, &rates).body;
    assert_eq!(body.fresh, rates.fresh_cap);
    assert_eq!(body.prepee, 0);
}

#[test]
fn void_empties_tea_only() {
    let rates = rates();
    let mut events = vec![Event::new(0, EventKind::Presence(present(false)))];
    beat(&mut events, 0, 3_000, 1_000);
    let before = fold(&events, &rates).body;
    assert!(before.prepee > 0);
    events.push(Event::new(
        3_000,
        EventKind::Voided {
            micro_ml: before.prepee,
        },
    ));
    let after = fold(&events, &rates).body;
    assert_eq!(after.prepee, 0);
    assert_eq!(after.fresh, before.fresh);

    let zero = fold(&[Event::new(0, EventKind::Voided { micro_ml: 1 })], &rates).body;
    assert_eq!(zero.prepee, 0);
    assert_eq!(zero.fresh, rates.fresh_initial);
    let acted = act(&zero, Work::Void, &rates, 0);
    assert!(acted.voided_micro_ml.is_none());
}

#[test]
fn silt_falls_only_while_away() {
    let rates = rates();
    let mut events = vec![Event::new(0, EventKind::Presence(present(true)))];
    beat(&mut events, 0, 10_000, 1_000);
    let sitting = fold(&events, &rates).body.silt;
    assert!(sitting > 0);
    events.push(Event::new(10_000, EventKind::Presence(away())));
    beat(&mut events, 10_000, 20_000, 1_000);
    let left = fold(&events, &rates).body.silt;
    assert!(left < sitting);
}

#[test]
fn repair_replaces_rise_and_other_channels_keep_going() {
    let rates = rates();
    let mut events = vec![Event::new(0, EventKind::Presence(present(true)))];
    beat(&mut events, 0, 5_000, 1_000);
    let risen = fold(&events, &rates).body;
    events.push(Event::new(5_000, EventKind::Presence(present(false))));
    events.push(Event::new(
        5_000,
        EventKind::RepairSet {
            channel: recoup_core::RepairChannel::Film,
            on: true,
        },
    ));
    beat(&mut events, 5_000, 6_000, 1_000);
    let rested = fold(&events, &rates).body;
    assert!(rested.film < risen.film);
    assert!(rested.cramp > risen.cramp);
    assert!(rested.repair_film);
}

#[test]
fn active_input_blocks_repair_fall() {
    let rates = rates();
    let mut events = vec![Event::new(0, EventKind::Presence(present(true)))];
    beat(&mut events, 0, 5_000, 1_000);
    let risen = fold(&events, &rates).body.film;
    events.push(Event::new(
        5_000,
        EventKind::RepairSet {
            channel: recoup_core::RepairChannel::Film,
            on: true,
        },
    ));
    beat(&mut events, 5_000, 6_000, 1_000);
    let still = fold(&events, &rates).body;
    assert!(still.film >= risen);
    assert!(still.repair_film);
}

#[test]
fn crash_gap_is_away_not_a_night_of_typing() {
    let rates = rates();
    let mut events = vec![
        Event::new(0, EventKind::ProcessStarted),
        Event::new(0, EventKind::Presence(present(true))),
    ];
    beat(&mut events, 0, 60_000, 1_000);
    let working = fold(&events, &rates).body.film;
    assert!(working > 0);
    events.push(Event::new(
        60_000 + 10 * 3_600_000,
        EventKind::ProcessStarted,
    ));
    let next = fold(&events, &rates).body;
    assert!(next.film < working);
    assert!(!next.repair_film);
}

#[test]
fn water_reset_holds_until_presence_returns() {
    let mut rates = rates();
    rates.water_reset_ms = 1_000;
    rates.metab_away_per_s = 5_000;
    let mut events = vec![Event::new(0, EventKind::Presence(away()))];
    events.push(Event::new(1_000, EventKind::Heartbeat));
    let snapped = fold(&events, &rates).body;
    assert_eq!(snapped.fresh, rates.fresh_initial);
    assert_eq!(snapped.prepee, 0);
    events.push(Event::new(5_000, EventKind::Heartbeat));
    let held = fold(&events, &rates).body;
    assert_eq!(held.fresh, rates.fresh_initial);
    assert_eq!(held.prepee, 0);

    let mut short = vec![Event::new(0, EventKind::Presence(away()))];
    short.push(Event::new(500, EventKind::Heartbeat));
    let brewing = fold(&short, &rates).body;
    assert!(brewing.prepee > 0);
    assert_ne!(brewing.fresh, rates.fresh_initial);
}

#[test]
fn presence_bits_ignore_idle_inside_the_window() {
    let sample = Sample {
        at_ms: 0,
        screen_on: true,
        locked: false,
        fullscreen: false,
        idle_ms: 1_000,
    };
    let p = presence_from(&sample, 20_000, 30 * 60_000);
    assert!(p.active_input);
    assert!(!p.away);
    let idle = Sample {
        idle_ms: 20_000,
        ..sample
    };
    let p = presence_from(&idle, 20_000, 30 * 60_000);
    assert!(!p.active_input);
    assert!(!p.away);
    let gone = Sample {
        idle_ms: 30 * 60_000,
        ..sample
    };
    assert!(presence_from(&gone, 20_000, 30 * 60_000).away);
}

#[test]
fn clear_above_line_is_rejected() {
    let err = load_str("film_clear = 90\nfilm_line = 60\n").unwrap_err();
    assert!(err.to_string().contains("film"));
}

#[test]
fn fresh_starts_usable() {
    let body = Body::new(&rates());
    assert!(body.fresh > Config::builtin().lines.fresh_line);
    assert_eq!(body.prepee, 0);
}

#[test]
fn ease_subtracts_from_the_folded_value() {
    let rates = rates();
    let mut events = vec![Event::new(0, EventKind::Presence(present(true)))];
    beat(&mut events, 0, 60_000, 1_000);
    let risen = fold(&events, &rates).body.silt;
    assert!(risen > 0);
    events.push(Event::new(60_000, EventKind::Presence(away())));
    events.push(Event::new(70_000, EventKind::Heartbeat));
    let after_away = fold(&events, &rates).body.silt;
    assert!(after_away < risen);
    let amount = 100;
    events.push(Event::new(
        70_000,
        EventKind::Eased {
            channel: recoup_core::Channel::Silt,
            amount,
        },
    ));
    let eased = fold(&events, &rates);
    assert_eq!(eased.body.silt, after_away.saturating_sub(amount));
    let pulse = eased
        .pulses
        .iter()
        .find(|p| p.reason == recoup_core::Reason::Ease)
        .unwrap();
    assert_eq!(pulse.before, after_away);
    assert_eq!(pulse.channel, recoup_core::Channel::Silt);
}
