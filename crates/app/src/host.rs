//! 窗口壳的宿主。采样进来，折叠、维护、链式走一遍，再决定通知或休息。
//! 做功仍走 triggers 里已经拍板的 `accept`。

use std::fs;
use std::path::{Path, PathBuf};

use recoup_core::{fold, presence_from, Config, Event, EventKind, Presence, Sample, Store, Work};
use recoup_triggers::{
    accept, maintenance, seat_after, Choice, PromptRecord, Request, Seat, Session,
};

use crate::cue::{choices_for, is_rest};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notify {
    pub id: String,
    pub text: String,
    pub choices: Vec<Choice>,
    pub fresh: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestFace {
    pub id: String,
    pub text: String,
}

pub struct Host {
    cfg: Config,
    now: i64,
    screen_on: bool,
    locked: bool,
    fullscreen: bool,
    idle_ms: i64,
    events: Vec<Event>,
    session: Session,
    seat: Seat,
    prompts: Vec<PromptRecord>,
    notify: Option<Notify>,
    rest: Option<RestFace>,
    busy: bool,
    data_dir: PathBuf,
    store: Store,
}

impl Host {
    pub fn open(dir: &Path) -> Result<Self, String> {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let store = Store::open(&dir.join("body.sqlite")).map_err(|e| e.to_string())?;
        let mut events = store.events().map_err(|e| e.to_string())?;
        let cfg = Config::builtin();
        let saved_now = events.last().map(|e| e.at_ms).unwrap_or(0);
        let mut now = saved_now;
        let new_from = events.len();
        let mut screen_on = true;
        let mut locked = false;
        let mut fullscreen = false;
        let mut idle_ms = 0i64;
        if events.is_empty() {
            events.push(Event::new(now, EventKind::ProcessStarted));
            events.push(Event::new(
                now,
                EventKind::Presence(Presence {
                    active_input: true,
                    screen_on: true,
                    locked: false,
                    fullscreen: false,
                    away: false,
                }),
            ));
        } else {
            if let Some(p) = events.iter().rev().find_map(|ev| match &ev.kind {
                EventKind::Presence(p) => Some(*p),
                _ => None,
            }) {
                screen_on = p.screen_on;
                locked = p.locked;
                fullscreen = p.fullscreen;
                if p.away && p.screen_on && !p.locked {
                    idle_ms = cfg.rates.session_gap_ms;
                } else if !(p.active_input && p.present()) {
                    idle_ms = cfg.rates.input_window_ms;
                }
            }
            let mut stopped_gap = false;
            if let Some((at_ms, wall)) = read_clock(dir) {
                if at_ms == saved_now {
                    let downtime = wall_ms().saturating_sub(wall).max(0);
                    if downtime > 0 {
                        events.push(Event::new(saved_now, EventKind::ProcessStopped));
                        now = saved_now.saturating_add(downtime);
                        stopped_gap = true;
                    }
                }
            }
            events.push(Event::new(now, EventKind::ProcessStarted));
            if stopped_gap {
                let bits = presence_from(
                    &Sample {
                        at_ms: now,
                        screen_on,
                        locked,
                        fullscreen,
                        idle_ms,
                    },
                    cfg.rates.input_window_ms,
                    cfg.rates.session_gap_ms,
                );
                events.push(Event::new(now, EventKind::Presence(bits)));
            }
        }
        let mut host = Self {
            cfg,
            now,
            screen_on,
            locked,
            fullscreen,
            idle_ms,
            events,
            session: Session::default(),
            seat: Seat::Sit,
            prompts: Vec::new(),
            notify: None,
            rest: None,
            busy: false,
            data_dir: dir.to_path_buf(),
            store,
        };
        host.persist_new(new_from);
        host.seat = seat_after(&host.events, Seat::Sit);
        host.prompts = prompt_records(&host.events);
        host.settle();
        Ok(host)
    }

    pub fn now(&self) -> i64 {
        self.now
    }

    #[cfg(test)]
    pub fn seat(&self) -> Seat {
        self.seat
    }

    pub fn notify(&self) -> Option<&Notify> {
        self.notify.as_ref()
    }

    pub fn rest(&self) -> Option<&RestFace> {
        self.rest.as_ref()
    }

    /// 这次打开的项都已经低于各自的 `clear`。边缘只表示这一位。
    pub fn edge_is_clear(&self) -> bool {
        let body = fold(&self.events, &self.cfg.rates).body;
        recoup_triggers::edge_clear(&self.session, &body, &self.cfg.lines)
    }

    pub fn person_present(&self) -> bool {
        self.bits().present()
    }

    #[cfg(test)]
    pub fn session(&self) -> &Session {
        &self.session
    }

    #[cfg(test)]
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    pub fn take_notify(&mut self) -> Option<Notify> {
        let notify = self.notify.as_mut()?;
        if !notify.fresh {
            return None;
        }
        notify.fresh = false;
        Some(notify.clone())
    }

    pub fn observe(
        &mut self,
        now_ms: i64,
        idle_ms: i64,
        screen_on: bool,
        locked: bool,
        fullscreen: bool,
    ) {
        if now_ms < self.now {
            return;
        }
        self.idle_ms = idle_ms.max(0);
        self.screen_on = screen_on;
        self.locked = locked;
        self.fullscreen = fullscreen;
        let bits = self.bits();
        let same = self.events.iter().rev().find_map(|ev| match &ev.kind {
            EventKind::Presence(p) => Some(*p),
            _ => None,
        }) == Some(bits);
        if now_ms == self.now && same {
            return;
        }
        self.now = now_ms;
        self.mark_time();
        self.settle();
    }

    pub fn choose(&mut self, choice: Choice) {
        let Some(id) = self.notify.as_ref().map(|n| n.id.clone()) else {
            return;
        };
        self.notify = None;
        let opened_solo_film = self.apply_choice(&id, choice);
        if opened_solo_film && self.idle_ms < self.cfg.rates.input_window_ms {
            // 点「接受」会刷新系统的最后输入。这一下是在应通知，不是回到工作。
            self.idle_ms = self.cfg.rates.input_window_ms;
        }
        self.settle();
    }

    /// 壳自己的点击仍是系统里最近的一次输入时，空闲至少算满一个输入窗。
    /// 之后真有新的键鼠，再按采样值来。
    pub fn observe_sample(
        &mut self,
        now_ms: i64,
        real_idle_ms: i64,
        screen_on: bool,
        locked: bool,
        fullscreen: bool,
        own_click_is_latest: bool,
    ) {
        let idle = idle_ignoring_own_click(
            real_idle_ms,
            own_click_is_latest,
            self.cfg.rates.input_window_ms,
        );
        self.observe(now_ms, idle, screen_on, locked, fullscreen);
    }

    /// 人在机器前才把这句算说出口。离开时不写 `Prompted`，等回到再试。
    pub fn show_opening(&mut self, req: Request) {
        if !self.bits().present() {
            return;
        }
        let before = self.events.len();
        self.events.push(Event::new(
            self.now,
            EventKind::Prompted {
                trigger: req.id.to_string(),
            },
        ));
        self.persist_new(before);
        self.prompts.push(PromptRecord {
            at_ms: self.now,
            trigger: req.id.to_string(),
        });
        if is_rest(&req) {
            self.rest = Some(RestFace {
                id: req.id.to_string(),
                text: req.text,
            });
            self.apply_choice(req.id, Choice::Ok);
        } else {
            self.notify = Some(Notify {
                id: req.id.to_string(),
                text: req.text,
                choices: choices_for(req.id),
                fresh: true,
            });
        }
    }

    fn settle(&mut self) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.write_maintenance();
        let body = fold(&self.events, &self.cfg.rates).body;
        let bits = self.bits();
        let out = recoup_triggers::walk(
            &body,
            &bits,
            &self.session,
            self.now,
            &self.prompts,
            &self.cfg.rates,
            &self.cfg.lines,
        );
        if let Some(req) = out.opening {
            self.show_opening(req);
            self.write_maintenance();
        }
        if self.session.surface.is_none() {
            self.rest = None;
        }
        self.busy = false;
    }

    fn write_maintenance(&mut self) {
        let body = fold(&self.events, &self.cfg.rates).body;
        let bits = self.bits();
        let m = maintenance(
            self.session.clone(),
            &body,
            &bits,
            self.now,
            &self.cfg.lines,
        );
        if !m.repairs_off.is_empty() {
            let before = self.events.len();
            for channel in m.repairs_off {
                self.events.push(Event::new(
                    self.now,
                    EventKind::RepairSet { channel, on: false },
                ));
            }
            self.persist_new(before);
        }
        self.session = m.session;
    }

    /// 打开了单独的烧屏修复（没有休息表面）时返回真。
    fn apply_choice(&mut self, id: &str, choice: Choice) -> bool {
        let got = accept(
            self.session.clone(),
            self.seat,
            id,
            choice,
            self.now,
            &self.cfg.lines,
        );
        let repair = got
            .works
            .iter()
            .any(|work| matches!(work, Work::Repair { .. }));
        if repair && !self.bits().present() {
            return false;
        }
        let opened_solo_film = got.works.iter().any(|work| {
            matches!(
                work,
                Work::Repair {
                    channel: recoup_core::RepairChannel::Film,
                    on: true
                }
            )
        }) && got.session.surface.is_none();
        self.session = got.session;
        self.seat = got.seat;
        self.apply_works(got.works);
        opened_solo_film
    }

    fn apply_works(&mut self, works: Vec<Work>) {
        let before = self.events.len();
        for work in works {
            match work {
                Work::Drink { micro_ml } => {
                    self.events
                        .push(Event::new(self.now, EventKind::Drank { micro_ml }));
                }
                Work::Void => {
                    let body = fold(&self.events, &self.cfg.rates).body;
                    if body.prepee > 0 {
                        self.events.push(Event::new(
                            self.now,
                            EventKind::Voided {
                                micro_ml: body.prepee,
                            },
                        ));
                    }
                }
                Work::Repair { channel, on } => {
                    self.events
                        .push(Event::new(self.now, EventKind::RepairSet { channel, on }));
                }
                Work::Ease { channel, amount } => {
                    self.events
                        .push(Event::new(self.now, EventKind::Eased { channel, amount }));
                }
            }
        }
        self.persist_new(before);
    }

    fn bits(&self) -> Presence {
        presence_from(
            &Sample {
                at_ms: self.now,
                screen_on: self.screen_on,
                locked: self.locked,
                fullscreen: self.fullscreen,
                idle_ms: self.idle_ms,
            },
            self.cfg.rates.input_window_ms,
            self.cfg.rates.session_gap_ms,
        )
    }

    fn mark_time(&mut self) {
        let before = self.events.len();
        let bits = self.bits();
        let changed = self.events.iter().rev().find_map(|ev| match &ev.kind {
            EventKind::Presence(p) => Some(*p),
            _ => None,
        }) != Some(bits);
        if changed {
            self.events
                .push(Event::new(self.now, EventKind::Presence(bits)));
        } else {
            self.events.push(Event::new(self.now, EventKind::Heartbeat));
        }
        self.persist_new(before);
    }

    fn persist_new(&mut self, from: usize) {
        for ev in &self.events[from..] {
            self.store.append(ev).ok();
        }
        if from < self.events.len() {
            remember_clock(&self.data_dir, self.now);
        }
    }
}

pub fn idle_ignoring_own_click(
    real_idle_ms: i64,
    own_click_is_latest: bool,
    input_window_ms: i64,
) -> i64 {
    let real_idle_ms = real_idle_ms.max(0);
    if own_click_is_latest {
        real_idle_ms.max(input_window_ms)
    } else {
        real_idle_ms
    }
}

fn prompt_records(events: &[Event]) -> Vec<PromptRecord> {
    events
        .iter()
        .filter_map(|ev| match &ev.kind {
            EventKind::Prompted { trigger } => Some(PromptRecord {
                at_ms: ev.at_ms,
                trigger: trigger.clone(),
            }),
            _ => None,
        })
        .collect()
}

fn wall_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn read_clock(dir: &Path) -> Option<(i64, i64)> {
    let text = fs::read_to_string(dir.join("clock.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some((v.get("at_ms")?.as_i64()?, v.get("wall_ms")?.as_i64()?))
}

fn remember_clock(dir: &Path, at_ms: i64) {
    let text = format!("{{\"at_ms\":{at_ms},\"wall_ms\":{}}}\n", wall_ms());
    let _ = fs::write(dir.join("clock.json"), text);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cue::Exercise;
    use recoup_core::{fold, Channel, RepairChannel};
    use recoup_triggers::POSTURE;

    fn host() -> (PathBuf, Host) {
        let dir = std::env::temp_dir().join(format!(
            "recoup-shell-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        let host = Host::open(&dir).unwrap();
        (dir, host)
    }

    #[test]
    fn posture_notifies_and_switch_eases_without_opening_rest() {
        let (dir, mut host) = host();
        let req = crate::cue::exercise_request(Exercise::Posture);
        let text = req.text.clone();
        host.show_opening(req);
        let notify = host.take_notify().unwrap();
        assert_eq!(notify.text, text);
        assert_eq!(notify.id, POSTURE);
        assert!(host.take_notify().is_none());
        assert!(host.rest().is_none());
        assert!(host.session().surface.is_none());
        host.choose(Choice::Ok);
        assert_eq!(host.seat(), Seat::Stand);
        assert!(host.events().iter().any(|ev| matches!(
            ev.kind,
            EventKind::Eased {
                channel: Channel::Silt,
                ..
            }
        )));
        assert!(host.notify().is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dismiss_posture_does_not_ease_or_flip() {
        let (dir, mut host) = host();
        host.show_opening(crate::cue::exercise_request(Exercise::Posture));
        host.choose(Choice::Dismiss);
        assert_eq!(host.seat(), Seat::Sit);
        assert!(host.events().iter().all(|ev| !matches!(
            ev.kind,
            EventKind::Eased { .. } | EventKind::Drank { .. } | EventKind::Voided { .. }
        )));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn water_sip_writes_drink_and_not_void() {
        let (dir, mut host) = host();
        host.show_opening(crate::cue::exercise_request(Exercise::Water));
        host.choose(Choice::Sip);
        let drank: Vec<_> = host
            .events()
            .iter()
            .filter_map(|ev| match &ev.kind {
                EventKind::Drank { micro_ml } => Some(*micro_ml),
                _ => None,
            })
            .collect();
        assert_eq!(drank, vec![host.cfg.lines.sip_micro_ml]);
        assert!(host
            .events()
            .iter()
            .all(|ev| !matches!(ev.kind, EventKind::Voided { .. })));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn settle_opening_accepts_and_opens_the_surface() {
        let (dir, mut host) = host();
        let req = crate::cue::exercise_request(Exercise::Rest);
        assert_eq!(req.text, "对焦环卡死在近处了，看远处几分钟拧松上点润滑");
        host.show_opening(req);
        assert!(host.notify().is_none());
        let rest = host.rest().unwrap();
        assert_eq!(rest.id, "cramp");
        assert_eq!(rest.text, "对焦环卡死在近处了，看远处几分钟拧松上点润滑");
        let channels = &host.session().surface.as_ref().unwrap().channels;
        assert_eq!(channels, &vec![RepairChannel::Cramp, RepairChannel::Film]);
        let body = fold(host.events(), &host.cfg.rates).body;
        assert!(body.repair_cramp && body.repair_film);
        assert!(host.events().iter().any(|ev| matches!(
            &ev.kind,
            EventKind::Prompted { trigger } if trigger == "cramp"
        )));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn away_does_not_present_or_prompt() {
        let (dir, mut host) = host();
        host.locked = true;
        host.show_opening(crate::cue::exercise_request(Exercise::Posture));
        assert!(host.notify().is_none());
        assert!(host.rest().is_none());
        assert!(host
            .events()
            .iter()
            .all(|ev| !matches!(ev.kind, EventKind::Prompted { .. })));
        host.locked = false;
        host.fullscreen = true;
        host.show_opening(crate::cue::exercise_request(Exercise::Water));
        assert!(host.notify().is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn leaving_closes_the_rest_surface() {
        let (dir, mut host) = host();
        host.show_opening(crate::cue::exercise_request(Exercise::Rest));
        assert!(host.rest().is_some());
        host.observe(host.now() + 1_000, 0, true, true, false);
        assert!(host.rest().is_none());
        assert!(host.session().surface.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn film_accept_survives_the_click_and_real_input_still_ends_it() {
        let (dir, mut host) = host();
        let cfg = recoup_core::Config::builtin();
        let mut body = recoup_core::Body::new(&cfg.rates);
        body.film = cfg.lines.film_line + 1;
        host.show_opening(crate::cue::opening_of(body));
        host.choose(Choice::Ok);
        assert!(fold(host.events(), &host.cfg.rates).body.repair_film);
        host.observe_sample(host.now() + 1_000, 0, true, false, false, true);
        assert!(fold(host.events(), &host.cfg.rates).body.repair_film);
        host.observe_sample(host.now() + 1_000, 0, true, false, false, false);
        assert!(!fold(host.events(), &host.cfg.rates).body.repair_film);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn own_click_does_not_shrink_a_real_idle() {
        assert_eq!(idle_ignoring_own_click(0, true, 20_000), 20_000);
        assert_eq!(idle_ignoring_own_click(25_000, true, 20_000), 25_000);
        assert_eq!(idle_ignoring_own_click(0, false, 20_000), 0);
    }

    #[test]
    fn water_notify_stays_while_rest_is_up() {
        let (dir, mut host) = host();
        host.show_opening(crate::cue::exercise_request(Exercise::Rest));
        host.show_opening(crate::cue::exercise_request(Exercise::Water));
        assert!(host.rest().is_some());
        let notify = host.notify().unwrap();
        assert_eq!(notify.id, "water");
        assert_eq!(notify.text, "壶里白水见底了，续一口，或者续一杯");
        let _ = fs::remove_dir_all(&dir);
    }
}
