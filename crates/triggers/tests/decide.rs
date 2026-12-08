use recoup_core::{Body, Config, Presence, RepairChannel};
use recoup_triggers::{
    accept, maintenance, walk, Choice, Kind, OnFullscreen, PromptRecord, Seat, Session, Surface,
    CRAMP, FILM, POSTURE, STUCK, WATER,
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

fn body_over_film() -> Body {
    let mut body = Body::new(&rates());
    body.film = lines().film_line + 1;
    body
}

#[test]
fn film_still_whispers_the_same_line() {
    let out = walk(
        &body_over_film(),
        &present(true, false),
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines(),
    );
    let req = out.opening.unwrap();
    assert_eq!(req.id, FILM);
    assert_eq!(req.kind, Kind::Whisper);
    assert_eq!(req.fullscreen, OnFullscreen::Allow);
    assert_eq!(req.text, "视网膜快烧屏了，移开视线眨一分钟刷新");
}

#[test]
fn cramp_still_settles_and_changes_line_with_silt() {
    let mut body = Body::new(&rates());
    body.cramp = lines().cramp_line + 1;
    let out = walk(
        &body,
        &present(true, false),
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines(),
    );
    let req = out.opening.unwrap();
    assert_eq!(req.id, CRAMP);
    assert_eq!(req.kind, Kind::Settle);
    assert_eq!(req.fullscreen, OnFullscreen::Hold);
    assert_eq!(req.text, "对焦环卡死在近处了，看远处几分钟拧松上点润滑");

    body.silt = lines().silt_line;
    let req = walk(
        &body,
        &present(true, false),
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines(),
    )
    .opening
    .unwrap();
    assert_eq!(req.id, CRAMP);
    assert_eq!(
        req.text,
        "对焦环卡死了，人也坐坨了，离座晃两分钟，看远把两样一块儿松开。"
    );
}

#[test]
fn posture_and_stuck_keep_their_lines() {
    let mut body = Body::new(&rates());
    body.silt = lines().silt_line + 1;
    let req = walk(
        &body,
        &present(true, false),
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines(),
    )
    .opening
    .unwrap();
    assert_eq!(req.id, POSTURE);
    assert_eq!(req.kind, Kind::Whisper);
    assert_eq!(
        req.text,
        "人像外卖面一样坐坨了，坐着闭眼拌不开，起来走两步抖散"
    );

    body.silt = 0;
    body.stuck = lines().stuck_line + 1;
    let req = walk(
        &body,
        &present(true, false),
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines(),
    )
    .opening
    .unwrap();
    assert_eq!(req.id, STUCK);
    assert_eq!(req.kind, Kind::Settle);
    assert_eq!(req.fullscreen, OnFullscreen::Hold);
    assert_eq!(req.text, "脑子后台挂满了，离开屏幕划掉几个");
}

#[test]
fn water_keeps_both_sentences() {
    let mut body = Body::new(&rates());
    body.fresh = lines().fresh_line - 1;
    let req = walk(
        &body,
        &present(true, false),
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines(),
    )
    .opening
    .unwrap();
    assert_eq!(req.id, WATER);
    assert_eq!(req.kind, Kind::Whisper);
    assert_eq!(req.fullscreen, OnFullscreen::Allow);
    assert_eq!(req.text, "壶里白水见底了，续一口，或者续一杯");

    body.fresh = lines().fresh_line;
    body.prepee = rates().prepee_cap;
    let tea = walk(
        &body,
        &present(true, false),
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines(),
    )
    .opening
    .unwrap();
    assert_eq!(tea.id, WATER);
    assert_eq!(tea.text, "泡好的茶攒够一壶了，一次倒掉");

    body.fresh = 0;
    let both = walk(
        &body,
        &present(true, false),
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines(),
    )
    .opening
    .unwrap();
    assert_eq!(
        both.text,
        "壶里白水见底了，续一口，或者续一杯泡好的茶攒够一壶了，一次倒掉"
    );
}

#[test]
fn posture_dismiss_does_not_change_seat() {
    let got = accept(
        Session::default(),
        Seat::Stand,
        POSTURE,
        Choice::Dismiss,
        0,
        &lines(),
    );
    assert!(got.works.is_empty());
    assert_eq!(got.seat, Seat::Stand);
}

#[test]
fn film_limit_turns_repair_off() {
    let mut body = Body::new(&rates());
    body.repair_film = true;
    let session = Session {
        film_solo_since: Some(0),
        ..Session::default()
    };
    let presence = present(false, false);
    let m = maintenance(
        session,
        &body,
        &presence,
        lines().film_repair_limit_ms,
        &lines(),
    );
    assert_eq!(m.repairs_off, vec![RepairChannel::Film]);
}

#[test]
fn dismiss_window_closes_after_clear_and_input() {
    let mut body = Body::new(&rates());
    body.repair_cramp = true;
    body.repair_film = true;
    body.cramp = 0;
    body.film = 0;
    let session = Session {
        surface: Some(Surface {
            channels: vec![RepairChannel::Cramp, RepairChannel::Film],
        }),
        clear_input_since: Some(0),
        film_solo_since: None,
    };
    let m = maintenance(
        session,
        &body,
        &present(true, false),
        lines().dismiss_window_ms,
        &lines(),
    );
    assert!(m.close_surface);
    assert!(m.session.surface.is_none());
    assert!(m.repairs_off.contains(&RepairChannel::Cramp));
}

#[test]
fn input_before_clear_keeps_surface() {
    let mut body = Body::new(&rates());
    body.repair_cramp = true;
    body.cramp = lines().cramp_clear + 1;
    let session = Session {
        surface: Some(Surface {
            channels: vec![RepairChannel::Cramp],
        }),
        ..Session::default()
    };
    let m = maintenance(session, &body, &present(true, false), 60_000, &lines());
    assert!(!m.close_surface);
    assert!(m.session.surface.is_some());
}

#[test]
fn water_urgency_takes_the_higher() {
    let mut body = Body::new(&rates());
    body.fresh = 0;
    body.prepee = lines().prepee_line + 1;
    let tea_low = speak_water(&body);
    let fresh_full = fresh_urgency(body.fresh);
    let tea_just = high_urgency(body.prepee, lines().prepee_line, rates().prepee_cap);
    assert!(tea_just < fresh_full);
    assert_eq!(tea_low, fresh_full.max(tea_just));

    body.fresh = lines().fresh_line - 1;
    body.prepee = rates().prepee_cap;
    let tea_full = speak_water(&body);
    let fresh_just = fresh_urgency(body.fresh);
    let tea_top = high_urgency(body.prepee, lines().prepee_line, rates().prepee_cap);
    assert!(fresh_just < tea_top);
    assert_eq!(tea_full, fresh_just.max(tea_top));
}

fn speak_water(body: &Body) -> i64 {
    walk(
        body,
        &present(true, false),
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines(),
    )
    .opening
    .unwrap()
    .urgency
}

fn fresh_urgency(fresh: i64) -> i64 {
    let line = lines().fresh_line;
    ((line - fresh) as i128 * 1_000_000 / line as i128) as i64
}

fn high_urgency(value: i64, line: i64, cap: i64) -> i64 {
    ((value - line) as i128 * 1_000_000 / (cap - line) as i128) as i64
}

#[test]
fn settle_label_does_not_stop_the_walk() {
    let mut body = Body::new(&rates());
    body.cramp = lines().cramp_line + 1;
    let session = Session {
        surface: Some(Surface {
            channels: vec![RepairChannel::Cramp],
        }),
        ..Session::default()
    };
    let away = Presence {
        active_input: false,
        screen_on: false,
        locked: true,
        fullscreen: true,
        away: true,
    };
    for presence in [present(true, true), away] {
        let req = walk(&body, &presence, &session, 0, &[], &rates(), &lines())
            .opening
            .unwrap();
        assert_eq!(req.id, CRAMP);
        assert_eq!(req.kind, Kind::Settle);
        assert_eq!(req.fullscreen, OnFullscreen::Hold);
    }

    let req = walk(
        &body_over_film(),
        &present(false, true),
        &Session::default(),
        0,
        &[],
        &rates(),
        &lines(),
    )
    .opening
    .unwrap();
    assert_eq!(req.id, FILM);
    assert_eq!(req.kind, Kind::Whisper);
}

#[test]
fn input_turns_solo_film_repair_off() {
    let mut body = Body::new(&rates());
    body.repair_film = true;
    let session = Session {
        film_solo_since: Some(0),
        ..Session::default()
    };
    let m = maintenance(session, &body, &present(true, false), 1_000, &lines());
    assert_eq!(m.repairs_off, vec![RepairChannel::Film]);
    assert!(m.session.film_solo_since.is_none());
}

#[test]
fn other_plugins_prompt_does_not_cool_this_one() {
    let body = body_over_film();
    let prompts = vec![PromptRecord {
        at_ms: 0,
        trigger: CRAMP.into(),
    }];
    let out = walk(
        &body,
        &present(true, false),
        &Session::default(),
        1_000,
        &prompts,
        &rates(),
        &lines(),
    );
    assert_eq!(out.opening.unwrap().id, FILM);
}
