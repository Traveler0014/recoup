use recoup_core::{evolve, fold, Body, Channel, Config, Event, EventKind, Presence, Reason, Work};
use recoup_triggers::{
    accept, complete, complete_chain, longest_away_ms, reject_settle, seat_after, walk, walk_with,
    Choice, EaseItem, Effect, Kind, OnFullscreen, PromptRecord, Reply, ReplyKind, Request, Seat,
    Session, StopAt, Surface, WalkOut, CRAMP, FILM, POSTURE, STUCK, WATER,
};

fn lines() -> recoup_core::Lines {
    Config::builtin().lines
}

fn rates() -> recoup_core::Rates {
    Config::builtin().rates
}

fn present(active: bool, fullscreen: bool) -> Presence {
    Presence {
        active_input: active,
        screen_on: true,
        locked: false,
        fullscreen,
        away: false,
    }
}

fn away_bits() -> Presence {
    Presence {
        active_input: false,
        screen_on: false,
        locked: true,
        fullscreen: false,
        away: true,
    }
}

fn req(id: &'static str, kind: Kind, fullscreen: OnFullscreen) -> Request {
    Request {
        id,
        urgency: 1,
        kind,
        text: id.to_string(),
        fullscreen,
    }
}

fn handle(opening: Option<Request>) -> Reply {
    Reply::Handle {
        opening,
        done: Vec::new(),
        effect: None,
    }
}

fn pass_with(effect: Option<Effect>) -> Reply {
    Reply::Pass { effect }
}

fn both(opening: Option<Request>, effect: Option<Effect>) -> Reply {
    Reply::Both {
        opening,
        done: Vec::new(),
        effect,
    }
}

fn ids(out: &WalkOut) -> Vec<&'static str> {
    out.trace.iter().map(|t| t.id).collect()
}

fn release(events: &mut Vec<Event>, out: &WalkOut, now: i64) {
    if let Some(opening) = &out.opening {
        events.push(Event::new(
            now,
            EventKind::Prompted {
                trigger: opening.id.to_string(),
            },
        ));
    }
}

fn count(events: &[Event], kind: &str) -> usize {
    events
        .iter()
        .filter(|ev| match (&ev.kind, kind) {
            (EventKind::Prompted { .. }, "prompted") => true,
            (EventKind::Eased { .. }, "eased") => true,
            (EventKind::Drank { .. }, "drank") => true,
            (EventKind::Voided { .. }, "voided") => true,
            (EventKind::RepairSet { .. }, "repair") => true,
            _ => false,
        })
        .count()
}

#[test]
fn under_line_releases_nothing_and_does_no_work() {
    let mut events = vec![Event::new(0, EventKind::Presence(present(true, false)))];
    let body = fold(&events, &rates()).body;
    let out = walk(
        &body,
        &present(true, false),
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines(),
    );
    assert!(out.opening.is_none());
    assert_eq!(out.stop, StopAt::End);
    assert_eq!(ids(&out), vec![FILM, CRAMP, POSTURE, STUCK, WATER]);
    release(&mut events, &out, 0);
    assert_eq!(count(&events, "prompted"), 0);
    assert_eq!(count(&events, "eased"), 0);
    assert_eq!(count(&events, "drank"), 0);
    assert_eq!(count(&events, "voided"), 0);
    assert_eq!(count(&events, "repair"), 0);
    assert_eq!(fold(&events, &rates()).body, body);
}

#[test]
fn first_opening_stays_and_only_one_prompt_is_written() {
    let mut events = vec![Event::new(0, EventKind::Presence(present(true, false)))];
    let before = fold(&events, &rates()).body;
    let out = walk_with(&[FILM, CRAMP, WATER], |id, _| match id {
        FILM => both(
            Some(req(FILM, Kind::Whisper, OnFullscreen::Allow)),
            Some(Effect {
                ease: vec![EaseItem {
                    channel: Channel::Silt,
                    amount: 1,
                }],
            }),
        ),
        CRAMP => both(Some(req(CRAMP, Kind::Settle, OnFullscreen::Hold)), None),
        _ => handle(Some(req(WATER, Kind::Whisper, OnFullscreen::Allow))),
    });
    assert_eq!(out.opening.as_ref().unwrap().id, FILM);
    assert_eq!(out.stop, StopAt::Plugin(WATER));
    assert_eq!(ids(&out), vec![FILM, CRAMP, WATER]);
    release(&mut events, &out, 0);
    assert_eq!(count(&events, "prompted"), 1);
    match &events.last().unwrap().kind {
        EventKind::Prompted { trigger } => assert_eq!(trigger, FILM),
        other => panic!("expected prompted, got {other:?}"),
    }
    assert_eq!(fold(&events, &rates()).body, before);
}

#[test]
fn handle_without_opening_stops_and_keeps_the_slot() {
    let stopped = walk_with(&[FILM, CRAMP], |id, _| {
        if id == FILM {
            handle(None)
        } else {
            handle(Some(req(CRAMP, Kind::Settle, OnFullscreen::Hold)))
        }
    });
    assert_eq!(stopped.stop, StopAt::Plugin(FILM));
    assert!(stopped.opening.is_none());
    assert_eq!(stopped.trace.len(), 1);
    assert_eq!(stopped.trace[0].kind, ReplyKind::Handle);
    assert!(!stopped.trace[0].carried_opening);

    let kept = walk_with(&[FILM, CRAMP], |id, _| match id {
        FILM => both(Some(req(FILM, Kind::Whisper, OnFullscreen::Allow)), None),
        _ => handle(None),
    });
    assert_eq!(kept.stop, StopAt::Plugin(CRAMP));
    assert_eq!(kept.opening.unwrap().id, FILM);
}

#[test]
fn disabled_plugin_is_skipped_and_the_rest_keep_order() {
    let mut lines = lines();
    lines.posture_on = false;
    let out = walk(
        &Body::new(&rates()),
        &present(true, false),
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines,
    );
    assert_eq!(ids(&out), vec![FILM, CRAMP, STUCK, WATER]);
    assert!(out.trace.iter().all(|t| t.id != POSTURE));
}

#[test]
fn pass_forwards_effect_and_handle_does_not() {
    let mark = Effect {
        ease: vec![EaseItem {
            channel: Channel::Silt,
            amount: 7,
        }],
    };
    let mut seen = None;
    let out = walk_with(&[FILM, CRAMP], |id, upstream| {
        if id == CRAMP {
            seen = upstream.cloned();
            handle(Some(req(CRAMP, Kind::Settle, OnFullscreen::Hold)))
        } else {
            pass_with(Some(mark.clone()))
        }
    });
    assert_eq!(seen, Some(mark));
    assert_eq!(out.opening.unwrap().id, CRAMP);
    assert_eq!(out.stop, StopAt::Plugin(CRAMP));

    let mut called = false;
    walk_with(&[FILM, CRAMP], |id, _| {
        if id == CRAMP {
            called = true;
        }
        Reply::Handle {
            opening: Some(req(FILM, Kind::Whisper, OnFullscreen::Allow)),
            done: Vec::new(),
            effect: Some(Effect::default()),
        }
    });
    assert!(!called);
}

#[test]
fn cooldown_uses_own_prompt_and_does_not_skip_the_call() {
    let mut body = Body::new(&rates());
    body.film = lines().film_line + 1;
    let now = lines().film_cooldown_ms - 1;
    let own = vec![PromptRecord {
        at_ms: 0,
        trigger: FILM.into(),
    }];
    let cooled = walk(
        &body,
        &present(true, false),
        &Session::default(),
        now,
        &own,
        &rates(),
        &lines(),
    );
    let film = cooled.trace.iter().find(|t| t.id == FILM).unwrap();
    assert!(!film.carried_opening);
    assert!(cooled.opening.as_ref().map(|r| r.id) != Some(FILM));
    assert_eq!(now - own[0].at_ms, lines().film_cooldown_ms - 1);

    let away = walk(
        &body,
        &away_bits(),
        &Session::default(),
        now,
        &own,
        &rates(),
        &lines(),
    );
    let film = away.trace.iter().find(|t| t.id == FILM).unwrap();
    assert!(!film.carried_opening);
    assert!(away.opening.as_ref().map(|r| r.id) != Some(FILM));

    let open = walk(
        &body,
        &present(true, false),
        &Session::default(),
        now,
        &[],
        &rates(),
        &lines(),
    );
    assert_eq!(open.opening.unwrap().id, FILM);
}

#[test]
fn fullscreen_and_surface_do_not_stop_the_host() {
    let quiet = Body::new(&rates());
    let full = present(true, true);
    let out = walk(
        &quiet,
        &full,
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines(),
    );
    assert_eq!(ids(&out), vec![FILM, CRAMP, POSTURE, STUCK, WATER]);

    let scripted = walk_with(&[FILM, CRAMP], |id, _| match id {
        FILM => pass_with(None),
        _ => handle(Some(req(CRAMP, Kind::Settle, OnFullscreen::Hold))),
    });
    assert_eq!(scripted.stop, StopAt::Plugin(CRAMP));
    let opening = scripted.opening.unwrap();
    assert_eq!(opening.id, CRAMP);
    assert_eq!(opening.kind, Kind::Settle);

    let none = walk_with(&[FILM, WATER], |_, _| pass_with(None));
    assert!(none.opening.is_none());
    assert_eq!(none.stop, StopAt::End);

    let mut surface = Session::default();
    surface.surface = Some(Surface {
        channels: vec![recoup_core::RepairChannel::Stuck],
    });
    let out = walk(
        &quiet,
        &present(true, false),
        &surface,
        0,
        &[],
        &rates(),
        &lines(),
    );
    assert_eq!(ids(&out), vec![FILM, CRAMP, POSTURE, STUCK, WATER]);

    let film = walk_with(&[FILM, CRAMP], |id, _| {
        if id == FILM {
            handle(Some(req(FILM, Kind::Whisper, OnFullscreen::Allow)))
        } else {
            handle(Some(req(CRAMP, Kind::Settle, OnFullscreen::Hold)))
        }
    });
    assert_eq!(film.stop, StopAt::Plugin(FILM));
    assert_eq!(film.opening.unwrap().id, FILM);
    assert_eq!(film.trace.len(), 1);

    let next = walk_with(&[FILM, CRAMP], |id, _| match id {
        FILM => pass_with(None),
        _ => handle(Some(req(CRAMP, Kind::Settle, OnFullscreen::Hold))),
    });
    assert_eq!(next.opening.unwrap().id, CRAMP);
    assert!(next.trace.iter().any(|t| t.id == CRAMP));
}

#[test]
fn presence_bits_do_not_remove_plugins_before_the_call() {
    let out = walk(
        &Body::new(&rates()),
        &away_bits(),
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines(),
    );
    assert_eq!(ids(&out), vec![FILM, CRAMP, POSTURE, STUCK, WATER]);
    assert!(out.opening.is_none());
}

const T: i64 = 10_000;

fn prompt_at(at: i64) -> PromptRecord {
    PromptRecord {
        at_ms: at,
        trigger: FILM.into(),
    }
}

fn with_threshold() -> recoup_core::Lines {
    let mut lines = lines();
    lines.away_complete_ms = T;
    lines.complete_ease = 400;
    lines
}

fn push_prompt(events: &mut Vec<Event>, at: i64) {
    events.push(Event::new(
        at,
        EventKind::Prompted {
            trigger: FILM.into(),
        },
    ));
}

#[test]
fn no_prompt_does_not_ease() {
    let mut events = vec![Event::new(0, EventKind::Presence(away_bits()))];
    events.push(Event::new(T * 4, EventKind::Heartbeat));
    let before = events.clone();
    let out = complete(&events, None, T * 4, &rates(), &with_threshold());
    assert!(!out.asked);
    assert!(out.works.is_empty());
    assert_eq!(events, before);
}

#[test]
fn ease_follows_the_longest_away_inside_the_prompt_window() {
    let lines = with_threshold();
    let rates = rates();

    let long = away_case(60_000, 60_000 + 2 * T, |events, p| {
        events.push(Event::new(p, EventKind::Presence(away_bits())));
        push_prompt(events, p);
    });
    assert_eased(&long.0, &long.1, 60_000 + 2 * T, &lines, &rates);

    let short = away_case(60_000, 60_000 + T / 2, |events, p| {
        events.push(Event::new(p, EventKind::Presence(away_bits())));
        push_prompt(events, p);
    });
    assert_not_eased(&short.0, 60_000 + T / 2, &lines, &rates);

    let longest_of_two = away_case(60_000, 60_000 + 2 * T + 1_000 + T / 2, |events, p| {
        events.push(Event::new(p, EventKind::Presence(away_bits())));
        push_prompt(events, p);
        events.push(Event::new(
            p + 2 * T,
            EventKind::Presence(present(true, false)),
        ));
        events.push(Event::new(
            p + 2 * T + 1_000,
            EventKind::Presence(away_bits()),
        ));
    });
    assert_eased(
        &longest_of_two.0,
        &longest_of_two.1,
        60_000 + 2 * T + 1_000 + T / 2,
        &lines,
        &rates,
    );

    let not_summed = away_case(60_000, 60_000 + T / 2 + 1_000 + T / 2, |events, p| {
        events.push(Event::new(p, EventKind::Presence(away_bits())));
        push_prompt(events, p);
        events.push(Event::new(
            p + T / 2,
            EventKind::Presence(present(true, false)),
        ));
        events.push(Event::new(
            p + T / 2 + 1_000,
            EventKind::Presence(away_bits()),
        ));
    });
    assert_not_eased(
        &not_summed.0,
        60_000 + T / 2 + 1_000 + T / 2,
        &lines,
        &rates,
    );

    let clipped = away_case(60_000, 65_000, |events, p| {
        events.push(Event::new(p - T, EventKind::Presence(away_bits())));
        push_prompt(events, p);
        events.push(Event::new(
            p + T / 2,
            EventKind::Presence(present(true, false)),
        ));
    });
    assert_eq!(
        longest_away_ms(&clipped.0, 60_000, 65_000, rates.heartbeat_gap_ms),
        T / 2
    );
    assert_not_eased(&clipped.0, 65_000, &lines, &rates);

    let heartbeat = away_case(60_000, 60_000 + 2 * T, |events, p| {
        events.push(Event::new(p, EventKind::Presence(away_bits())));
        push_prompt(events, p);
        events.push(Event::new(p + T, EventKind::Heartbeat));
    });
    assert_eq!(
        longest_away_ms(&heartbeat.0, 60_000, 60_000 + 2 * T, rates.heartbeat_gap_ms),
        2 * T
    );
    assert_eased(&heartbeat.0, &heartbeat.1, 60_000 + 2 * T, &lines, &rates);

    let fault = away_case(60_000, 60_000 + T, |events, p| {
        events.push(Event::new(p, EventKind::ProcessStopped));
        push_prompt(events, p);
    });
    assert_eased(&fault.0, &fault.1, 60_000 + T, &lines, &rates);
}

fn away_case(p: i64, now: i64, fill: impl FnOnce(&mut Vec<Event>, i64)) -> (Vec<Event>, Body) {
    let mut events = vec![Event::new(0, EventKind::Presence(present(true, false)))];
    events.push(Event::new(p, EventKind::Heartbeat));
    fill(&mut events, p);
    events.push(Event::new(now, EventKind::Heartbeat));
    let body = fold(&events, &rates()).body;
    (events, body)
}

fn assert_eased(
    events: &[Event],
    before: &Body,
    now: i64,
    lines: &recoup_core::Lines,
    rates: &recoup_core::Rates,
) {
    let prompt = prompt_at(60_000);
    let out = complete(events, Some(&prompt), now, rates, lines);
    assert!(out.asked);
    assert_eq!(out.stop, StopAt::Plugin(FILM));
    assert_eq!(out.trace.len(), 1);
    assert_eq!(
        out.works,
        vec![Work::Ease {
            channel: Channel::Silt,
            amount: lines.complete_ease,
        }]
    );
    let mut next = events.to_vec();
    for work in &out.works {
        if let Work::Ease { channel, amount } = work {
            next.push(Event::new(
                now,
                EventKind::Eased {
                    channel: *channel,
                    amount: *amount,
                },
            ));
        }
    }
    assert_eq!(count(&next, "drank"), 0);
    assert_eq!(count(&next, "voided"), 0);
    let after = fold(&next, rates).body;
    assert_eq!(
        after.silt,
        before.silt.saturating_sub(lines.complete_ease).max(0)
    );
    assert!(after.silt < before.silt);
    let pulse = fold(&next, rates)
        .pulses
        .into_iter()
        .find(|p| p.reason == Reason::Ease)
        .unwrap();
    assert_eq!(pulse.before, before.silt);
    assert_eq!(pulse.channel, Channel::Silt);
}

fn assert_not_eased(
    events: &[Event],
    now: i64,
    lines: &recoup_core::Lines,
    rates: &recoup_core::Rates,
) {
    let before = events.to_vec();
    let out = complete(events, Some(&prompt_at(60_000)), now, rates, lines);
    assert!(!out.asked);
    assert!(out.works.is_empty());
    assert!(out.trace.is_empty());
    assert_eq!(events, before.as_slice());
}

#[test]
fn complete_chain_keeps_only_the_ease_a_plugin_does_itself() {
    let lines = with_threshold();
    let mut seen = None;
    let out = complete_chain(FILM, &lines, |id, upstream| match id {
        FILM => Reply::Pass {
            effect: Some(Effect {
                ease: vec![EaseItem {
                    channel: Channel::Film,
                    amount: 1,
                }],
            }),
        },
        CRAMP => {
            seen = upstream.cloned();
            Reply::Handle {
                opening: None,
                done: vec![EaseItem {
                    channel: Channel::Silt,
                    amount: lines.complete_ease,
                }],
                effect: None,
            }
        }
        _ => pass_with(None),
    });
    assert!(out.asked);
    assert_eq!(out.stop, StopAt::Plugin(CRAMP));
    assert_eq!(seen.unwrap().ease[0].channel, Channel::Film);
    assert_eq!(
        out.works,
        vec![Work::Ease {
            channel: Channel::Silt,
            amount: lines.complete_ease,
        }]
    );
}

#[test]
fn posture_switch_eases_silt_and_flips_seat() {
    let mut lines = lines();
    let amount = 500;
    lines.posture_ease = amount;
    let mut events = vec![Event::new(0, EventKind::Presence(present(true, false)))];
    events.push(Event::new(60_000, EventKind::Heartbeat));
    let risen = fold(&events, &rates()).body.silt;
    assert!(risen > amount);
    assert!(fold(&events, &rates())
        .pulses
        .iter()
        .all(|p| p.reason != Reason::Away));
    let got = accept(
        Session::default(),
        Seat::Sit,
        POSTURE,
        Choice::Ok,
        60_000,
        &lines,
    );
    assert_eq!(got.seat, Seat::Stand);
    assert!(got.session.surface.is_none());
    assert_eq!(
        got.works,
        vec![Work::Ease {
            channel: Channel::Silt,
            amount,
        }]
    );
    events.push(Event::new(
        60_000,
        EventKind::Eased {
            channel: Channel::Silt,
            amount,
        },
    ));
    assert_eq!(fold(&events, &rates()).body.silt, risen - amount);
    assert_eq!(count(&events, "repair"), 0);

    let mut away = vec![Event::new(0, EventKind::Presence(present(true, false)))];
    away.push(Event::new(60_000, EventKind::Heartbeat));
    away.push(Event::new(60_000, EventKind::Presence(away_bits())));
    away.push(Event::new(70_000, EventKind::Heartbeat));
    let after_away = fold(&away, &rates()).body.silt;
    assert!(after_away < risen);
    away.push(Event::new(
        70_000,
        EventKind::Eased {
            channel: Channel::Silt,
            amount,
        },
    ));
    let folded = fold(&away, &rates());
    assert_eq!(folded.body.silt, after_away.saturating_sub(amount));
    let pulse = folded
        .pulses
        .iter()
        .find(|p| p.reason == Reason::Ease)
        .unwrap();
    assert_eq!(pulse.before, after_away);

    let dismissed = accept(
        Session::default(),
        Seat::Stand,
        POSTURE,
        Choice::Dismiss,
        0,
        &lines,
    );
    assert!(dismissed.works.is_empty());
    assert_eq!(dismissed.seat, Seat::Stand);
}

#[test]
fn process_restart_sits_and_lock_keeps_the_seat() {
    let restarted = vec![
        Event::new(0, EventKind::ProcessStopped),
        Event::new(1_000, EventKind::ProcessStarted),
    ];
    assert_eq!(seat_after(&restarted, Seat::Stand), Seat::Sit);
    assert_eq!(
        fold(&restarted, &rates()).body.silt,
        Body::new(&rates()).silt
    );

    let locked = Presence {
        active_input: false,
        screen_on: true,
        locked: true,
        fullscreen: false,
        away: true,
    };
    let dark = Presence {
        active_input: false,
        screen_on: false,
        locked: false,
        fullscreen: false,
        away: true,
    };
    let idle = Presence {
        active_input: false,
        screen_on: true,
        locked: false,
        fullscreen: false,
        away: true,
    };
    for bits in [locked, dark, idle] {
        let events = vec![Event::new(0, EventKind::Presence(bits))];
        assert_eq!(seat_after(&events, Seat::Stand), Seat::Stand);
    }
}

#[test]
fn sitting_drink_and_void_do_not_ease_or_flip() {
    let mut events = vec![Event::new(0, EventKind::Presence(present(true, false)))];
    events.push(Event::new(60_000, EventKind::Heartbeat));
    let before = fold(&events, &rates()).body;
    assert!(before.silt > 0);
    assert!(before.prepee > 0);
    let session = Session {
        surface: Some(Surface {
            channels: vec![recoup_core::RepairChannel::Stuck],
        }),
        ..Session::default()
    };

    let sip = accept(
        session.clone(),
        Seat::Sit,
        WATER,
        Choice::Sip,
        60_000,
        &lines(),
    );
    assert_eq!(
        sip.works,
        vec![Work::Drink {
            micro_ml: lines().sip_micro_ml,
        }]
    );
    assert_eq!(sip.seat, Seat::Sit);
    assert_eq!(sip.session, session);

    let cup = accept(
        session.clone(),
        Seat::Sit,
        WATER,
        Choice::Cup,
        60_000,
        &lines(),
    );
    assert_eq!(
        cup.works,
        vec![Work::Drink {
            micro_ml: lines().cup_micro_ml,
        }]
    );
    assert_ne!(lines().sip_micro_ml, lines().cup_micro_ml);

    let voided = accept(
        session.clone(),
        Seat::Sit,
        WATER,
        Choice::Void,
        60_000,
        &lines(),
    );
    assert_eq!(voided.works, vec![Work::Void]);
    assert_eq!(voided.seat, Seat::Sit);
    assert_eq!(voided.session.surface, session.surface);

    let mut drank = events.clone();
    drank.push(Event::new(
        60_000,
        EventKind::Drank {
            micro_ml: lines().cup_micro_ml,
        },
    ));
    let after_drink = fold(&drank, &rates()).body;
    assert_eq!(after_drink.silt, before.silt);
    assert_eq!(count(&drank, "voided"), 0);
    assert_eq!(count(&drank, "eased"), 0);

    let mut poured = events.clone();
    poured.push(Event::new(
        60_000,
        EventKind::Voided {
            micro_ml: before.prepee,
        },
    ));
    let after_void = fold(&poured, &rates()).body;
    assert_eq!(after_void.silt, before.silt);
    assert_eq!(after_void.prepee, 0);
    assert_eq!(count(&poured, "drank"), 0);
    assert_eq!(count(&poured, "eased"), 0);
}

#[test]
fn reject_settle_leaves_fatigue_and_adds_no_time() {
    let mut events = vec![Event::new(0, EventKind::Presence(present(true, false)))];
    events.push(Event::new(60_000, EventKind::Heartbeat));
    let at_reject = fold(&events, &rates()).body;
    assert!(at_reject.cramp > 0);
    let log = reject_settle(CRAMP, 60_000);
    assert_eq!(log.trigger, CRAMP);
    assert_eq!(count(&events, "eased"), 0);
    assert_eq!(count(&events, "repair"), 0);

    let mut stayed = events.clone();
    stayed.push(Event::new(120_000, EventKind::Heartbeat));
    let later = fold(&stayed, &rates()).body;
    let evolved = evolve(
        &at_reject,
        &present(true, false),
        60_000,
        0,
        &rates(),
        120_000,
    );
    assert_eq!(later, evolved.body);
    assert!(later.cramp > at_reject.cramp);
    assert_eq!(fold(&stayed, &rates()).body, later);
}
