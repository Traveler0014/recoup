use recoup_core::{Body, Config, Presence, RepairChannel};
use recoup_triggers::{
    accept, maintenance, poll, Choice, Kind, OnFullscreen, PromptRecord, Session, Surface, CRAMP,
    FILM, FRESH, PREPEE, SILT,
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
fn film_whisper_while_fullscreen_settle_holds() {
    let mut body = body_over_film();
    body.cramp = lines().cramp_line + 5_000;
    let req = poll(
        &body,
        &present(true, true),
        0,
        &[],
        &rates(),
        &lines(),
        false,
    )
    .unwrap();
    assert_eq!(req.id, FILM);
    assert_eq!(req.kind, Kind::Whisper);
    body.film = 0;
    assert!(poll(
        &body,
        &present(true, true),
        0,
        &[],
        &rates(),
        &lines(),
        false
    )
    .is_none());
    let req = poll(
        &body,
        &present(true, false),
        0,
        &[],
        &rates(),
        &lines(),
        false,
    )
    .unwrap();
    assert_eq!(req.id, CRAMP);
    assert_eq!(req.fullscreen, OnFullscreen::Hold);
}

#[test]
fn one_prompt_and_water_wins_ties() {
    let mut body = Body::new(&rates());
    body.prepee = rates().prepee_cap;
    body.fresh = 0;
    let req = poll(
        &body,
        &present(false, false),
        0,
        &[],
        &rates(),
        &lines(),
        false,
    )
    .unwrap();
    assert_eq!(req.id, PREPEE);
}

#[test]
fn surface_blocks_fatigue_not_tea() {
    let mut body = body_over_film();
    body.prepee = rates().prepee_cap;
    let req = poll(
        &body,
        &present(false, false),
        0,
        &[],
        &rates(),
        &lines(),
        true,
    )
    .unwrap();
    assert_eq!(req.id, PREPEE);
}

#[test]
fn cooldown_suppresses_repeat() {
    let body = body_over_film();
    let prompts = vec![PromptRecord {
        at_ms: 0,
        trigger: FILM.into(),
    }];
    assert!(poll(
        &body,
        &present(true, false),
        1_000,
        &prompts,
        &rates(),
        &lines(),
        false
    )
    .is_none());
}

#[test]
fn silt_dismiss_does_not_change_body() {
    let body = Body::new(&rates());
    let session = Session::default();
    let got = accept(session, SILT, Choice::Dismiss, 0, &lines());
    assert!(got.works.is_empty());
    assert_eq!(body, Body::new(&rates()));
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
fn cramp_changes_line_when_silt_is_over() {
    let mut body = Body::new(&rates());
    body.cramp = lines().cramp_line + 1;
    body.silt = lines().silt_line;
    let req = poll(
        &body,
        &present(true, false),
        0,
        &[],
        &rates(),
        &lines(),
        false,
    )
    .unwrap();
    assert_eq!(req.id, CRAMP);
    assert!(req.text.contains("坐坨"));
}

#[test]
fn away_does_not_speak() {
    let mut away = present(false, false);
    away.away = true;
    assert!(poll(&body_over_film(), &away, 0, &[], &rates(), &lines(), false,).is_none());
}

#[test]
fn fresh_below_line_asks_for_water() {
    let mut body = Body::new(&rates());
    body.fresh = lines().fresh_line - 1;
    let req = poll(
        &body,
        &present(true, false),
        0,
        &[],
        &rates(),
        &lines(),
        false,
    )
    .unwrap();
    assert_eq!(req.id, FRESH);
}
