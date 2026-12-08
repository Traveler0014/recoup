//! 试跑用的宿主。时间可以快进。数值只由演进和做功改变。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use recoup_core::{
    fold, presence_from, Body, Config, Event, EventKind, Presence, Pulse, Reason, Sample, Store,
    Work, MILLI,
};
use recoup_triggers::{
    accept, complete, edge_clear, maintenance, seat_after, tray, walk, Choice, PromptRecord,
    Request, Seat, Session,
};

pub struct World {
    pub cfg: Config,
    pub now: i64,
    pub screen_on: bool,
    pub locked: bool,
    pub fullscreen: bool,
    pub input_held: bool,
    pub idle_ms: i64,
    pub events: Vec<Event>,
    pub session: Session,
    pub seat: Seat,
    pub prompts: Vec<PromptRecord>,
    pub spoken: Option<Request>,
    pub debug: bool,
    /// 为真时键鼠、亮屏、锁屏、全屏来自这台电脑，不走页面上的开关。
    pub live: bool,
    /// 是否已经收到过显示器电源通知。没收到时亮屏只是先当作亮着。
    pub screen_known: bool,
    pub logged_pulses: usize,
    data_dir: PathBuf,
    store: Store,
}

impl World {
    pub fn open(dir: &Path, debug: bool) -> Result<Self, String> {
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
        let mut input_held = true;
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
                input_held = p.active_input && p.present();
                if p.away && p.screen_on && !p.locked {
                    // 离开来自空闲超过 session_gap。把 idle 收成输入窗口会让下一次采样变回在场，水循环的保持也被清掉。
                    idle_ms = cfg.rates.session_gap_ms;
                } else if !input_held {
                    idle_ms = cfg.rates.input_window_ms;
                }
            }
            // 上次记下的墙钟和模型时间对齐时，停机这段按离开演进。
            // 对不齐就不编一段空档，避免把旧库的时间轴拉飞。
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
                // ProcessStopped 会把折叠里的在场改成离开。不把当前样本写回去的话，
                // 之后心跳对得上旧的 Presence，就只追加心跳，身体会一直按离开演进。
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
        let mut world = Self {
            cfg,
            now,
            screen_on,
            locked,
            fullscreen,
            input_held,
            idle_ms,
            events,
            session: Session::default(),
            seat: Seat::Sit,
            prompts: Vec::new(),
            spoken: None,
            debug,
            live: false,
            screen_known: false,
            logged_pulses: 0,
            data_dir: dir.to_path_buf(),
            store,
        };
        world.persist_new(new_from);
        world.seat = seat_after(&world.events, Seat::Sit);
        world.prompts = prompt_records(&world.events);
        world.settle();
        if debug {
            world.rewrite_debug();
        }
        Ok(world)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn advance(&mut self, mut dt: i64) {
        if dt < 0 {
            dt = 0;
        }
        let end = self.now.saturating_add(dt);
        while self.now < end {
            let chunk = self.chunk(end);
            self.now += chunk;
            if self.input_held {
                self.idle_ms = 0;
            } else {
                self.idle_ms = self.idle_ms.saturating_add(chunk);
            }
            self.mark_time();
        }
        self.settle();
    }

    pub fn set_input(&mut self, held: bool) {
        self.input_held = held;
        if held {
            self.idle_ms = 0;
        } else if self.idle_ms < self.cfg.rates.input_window_ms {
            // 试跑开关表示「手已经停过输入窗口」，不用再等 20 秒才让修复生效。
            self.idle_ms = self.cfg.rates.input_window_ms;
        }
        self.mark_time();
        self.settle();
    }

    pub fn set_screen(&mut self, on: bool) {
        self.screen_on = on;
        self.mark_time();
        self.settle();
    }

    pub fn set_locked(&mut self, on: bool) {
        self.locked = on;
        self.mark_time();
        self.settle();
    }

    pub fn set_fullscreen(&mut self, on: bool) {
        self.fullscreen = on;
        self.mark_time();
        self.settle();
    }

    /// 用这一拍从操作系统读到的样本推进时间。空闲时间用采样值，不再按「键鼠按着」清零。
    pub fn observe(
        &mut self,
        now_ms: i64,
        idle_ms: i64,
        screen_on: bool,
        screen_known: bool,
        locked: bool,
        fullscreen: bool,
    ) {
        if now_ms < self.now {
            return;
        }
        self.input_held = false;
        self.idle_ms = idle_ms.max(0);
        self.screen_on = screen_on;
        self.screen_known = screen_known;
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

    pub fn set_debug(&mut self, on: bool) {
        self.debug = on;
        if on {
            self.rewrite_debug();
        }
    }

    pub fn accept(&mut self, id: &str, choice: Choice) {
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
            // 折叠会丢掉不在场时的 RepairSet。提示留着，等回到机器前再接受。
            return;
        }
        self.spoken = None;
        self.session = got.session;
        self.seat = got.seat;
        self.apply_works(got.works);
        self.settle();
    }

    /// 点完成。离席按这句提示出现到这次点击之间最长的一段算，不够就不写。
    pub fn complete_spoken(&mut self) {
        let Some(trigger) = self.spoken.as_ref().map(|s| s.id) else {
            return;
        };
        let prompt = self
            .prompts
            .iter()
            .rev()
            .find(|p| p.trigger == trigger)
            .cloned();
        let Some(prompt) = prompt else {
            return;
        };
        let out = complete(
            &self.events,
            Some(&prompt),
            self.now,
            &self.cfg.rates,
            &self.cfg.lines,
        );
        if !out.asked {
            return;
        }
        let works: Vec<Work> = out
            .works
            .into_iter()
            .filter(|work| matches!(work, Work::Ease { .. }))
            .collect();
        if works.is_empty() {
            return;
        }
        self.spoken = None;
        self.apply_works(works);
        self.settle();
    }

    pub fn tray(&mut self, action: Choice) {
        if let Some(work) = tray(action, &self.cfg.lines) {
            self.apply_works(vec![work]);
            self.settle();
        }
    }

    pub fn state(&self) -> serde_json::Value {
        let body = fold(&self.events, &self.cfg.rates).body;
        let presence = self.bits();
        serde_json::json!({
            "now_ms": self.now,
            "elapsed": format_elapsed(self.now),
            "debug": self.debug,
            "live": self.live,
            "screen_known": self.screen_known,
            "data_dir": self.data_dir.display().to_string(),
            "input_held": self.input_held,
            "idle_ms": self.idle_ms,
            "presence": {
                "active_input": presence.active_input,
                "screen_on": presence.screen_on,
                "locked": presence.locked,
                "fullscreen": presence.fullscreen,
                "away": presence.away,
                "present": presence.present(),
            },
            "repair": {
                "film": body.repair_film,
                "cramp": body.repair_cramp,
                "stuck": body.repair_stuck,
            },
            "surface": self.session.surface.as_ref().map(|s| {
                s.channels.iter().map(|c| repair_name(*c)).collect::<Vec<_>>()
            }),
            "edge_clear": edge_clear(&self.session, &body, &self.cfg.lines),
            "seat": match self.seat {
                Seat::Sit => "sit",
                Seat::Stand => "stand",
            },
            "metrics": metric_json(&body, &self.cfg),
            "spoken": self.spoken.as_ref().map(|r| serde_json::json!({
                "id": r.id,
                "text": r.text,
                "kind": format!("{:?}", r.kind),
            })),
            "log_tail": tail_pulses(&fold(&self.events, &self.cfg.rates).pulses, 40),
        })
    }

    fn chunk(&self, end: i64) -> i64 {
        let mut chunk = end - self.now;
        chunk = chunk.min(self.cfg.rates.heartbeat_ms);
        if !self.input_held {
            for boundary in [
                self.cfg.rates.input_window_ms,
                self.cfg.rates.session_gap_ms,
            ] {
                if self.idle_ms < boundary {
                    chunk = chunk.min(boundary - self.idle_ms);
                }
            }
        }
        chunk.max(1).min(end - self.now)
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

    fn settle(&mut self) {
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
        let body = fold(&self.events, &self.cfg.rates).body;
        let out = walk(
            &body,
            &bits,
            &self.session,
            self.now,
            &self.prompts,
            &self.cfg.rates,
            &self.cfg.lines,
        );
        if let Some(req) = out.opening {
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
            self.spoken = Some(req);
        }
        self.append_debug();
    }

    fn persist_new(&mut self, from: usize) {
        for ev in &self.events[from..] {
            self.store.append(ev).ok();
        }
        if from < self.events.len() {
            remember_clock(&self.data_dir, self.now);
        }
    }

    fn append_debug(&mut self) {
        if !self.debug {
            return;
        }
        let pulses = fold(&self.events, &self.cfg.rates).pulses;
        if self.logged_pulses > pulses.len() {
            self.logged_pulses = 0;
        }
        if self.logged_pulses == pulses.len() {
            return;
        }
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.data_dir.join("debug.jsonl"))
        {
            for pulse in &pulses[self.logged_pulses..] {
                let _ = writeln!(file, "{}", pulse_line(pulse));
            }
        }
        self.logged_pulses = pulses.len();
    }

    fn rewrite_debug(&mut self) {
        let pulses = fold(&self.events, &self.cfg.rates).pulses;
        let mut text = String::new();
        for pulse in &pulses {
            text.push_str(&pulse_line(pulse));
            text.push('\n');
        }
        let _ = fs::write(self.data_dir.join("debug.jsonl"), text);
        self.logged_pulses = pulses.len();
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

fn metric_json(body: &Body, cfg: &Config) -> serde_json::Value {
    let rows = [
        (
            "film",
            "视网膜烧屏",
            body.film,
            cfg.rates.film_cap,
            cfg.lines.film_line,
            false,
        ),
        (
            "cramp",
            "对焦环卡死",
            body.cramp,
            cfg.rates.cramp_cap,
            cfg.lines.cramp_line,
            false,
        ),
        (
            "silt",
            "坐坨了",
            body.silt,
            cfg.rates.silt_cap,
            cfg.lines.silt_line,
            false,
        ),
        (
            "stuck",
            "后台满了",
            body.stuck,
            cfg.rates.stuck_cap,
            cfg.lines.stuck_line,
            false,
        ),
        (
            "fresh",
            "白水",
            body.fresh,
            cfg.rates.fresh_cap,
            cfg.lines.fresh_line,
            true,
        ),
        (
            "prepee",
            "泡好的茶",
            body.prepee,
            cfg.rates.prepee_cap,
            cfg.lines.prepee_line,
            false,
        ),
    ];
    rows.iter()
        .map(|(id, name, value, cap, line, low_is_bad)| {
            serde_json::json!({
                "id": id,
                "name": name,
                "value": (*value as f64) / MILLI as f64,
                "cap": (*cap as f64) / MILLI as f64,
                "line": (*line as f64) / MILLI as f64,
                "unit": if *id == "fresh" || *id == "prepee" { "毫升" } else { "点" },
                "low_is_bad": low_is_bad,
            })
        })
        .collect()
}

fn tail_pulses(pulses: &[Pulse], n: usize) -> Vec<serde_json::Value> {
    pulses
        .iter()
        .rev()
        .take(n)
        .map(pulse_json)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

fn pulse_json(pulse: &Pulse) -> serde_json::Value {
    serde_json::json!({
        "at_ms": pulse.at_ms,
        "channel": channel_name(pulse.channel),
        "before": (pulse.before as f64) / MILLI as f64,
        "after": (pulse.after as f64) / MILLI as f64,
        "reason": reason_name(pulse.reason),
    })
}

fn pulse_line(pulse: &Pulse) -> String {
    pulse_json(pulse).to_string()
}

fn channel_name(channel: recoup_core::Channel) -> &'static str {
    match channel {
        recoup_core::Channel::Film => "视网膜烧屏",
        recoup_core::Channel::Cramp => "对焦环卡死",
        recoup_core::Channel::Silt => "坐坨了",
        recoup_core::Channel::Stuck => "后台满了",
        recoup_core::Channel::Fresh => "白水",
        recoup_core::Channel::Prepee => "泡好的茶",
    }
}

fn repair_name(channel: recoup_core::RepairChannel) -> &'static str {
    match channel {
        recoup_core::RepairChannel::Film => "视网膜烧屏",
        recoup_core::RepairChannel::Cramp => "对焦环卡死",
        recoup_core::RepairChannel::Stuck => "后台满了",
    }
}

fn reason_name(reason: Reason) -> &'static str {
    match reason {
        Reason::Rise => "rise",
        Reason::Repair => "repair",
        Reason::Away => "away",
        Reason::Metab => "metab",
        Reason::Sweat => "sweat",
        Reason::Drink => "drink",
        Reason::Void => "void",
        Reason::WaterReset => "water_reset",
        Reason::Ease => "ease",
    }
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

fn format_elapsed(ms: i64) -> String {
    let total = ms / 1000;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twenty_minutes_of_typing_crosses_film_line() {
        let dir = std::env::temp_dir().join(format!("recoup-demo-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut world = World::open(&dir, true).unwrap();
        world.advance(20 * 60_000);
        let body = fold(&world.events, &world.cfg.rates).body;
        assert!(body.film >= world.cfg.lines.film_line);
        assert!(world.spoken.as_ref().is_some_and(|r| r.id == "film"));
        assert!(dir.join("debug.jsonl").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn releasing_keys_lets_film_repair_fall() {
        let dir = std::env::temp_dir().join(format!("recoup-demo-repair-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut world = World::open(&dir, true).unwrap();
        world.advance(20 * 60_000);
        world.set_input(false);
        assert!(!world.bits().active_input);
        assert!(world.bits().present());
        let before = fold(&world.events, &world.cfg.rates).body.film;
        world.accept("film", Choice::Ok);
        assert!(fold(&world.events, &world.cfg.rates).body.repair_film);
        world.advance(30_000);
        let after = fold(&world.events, &world.cfg.rates).body;
        assert!(after.repair_film);
        assert!(after.film < before);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reopen_keeps_long_absence_and_water_hold() {
        let dir = std::env::temp_dir().join(format!("recoup-demo-away-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut world = World::open(&dir, false).unwrap();
        world.set_input(false);
        let until_hold =
            world.cfg.rates.session_gap_ms - world.idle_ms + world.cfg.rates.water_reset_ms;
        world.advance(until_hold);
        let held = fold(&world.events, &world.cfg.rates).body;
        assert!(world.bits().away);
        assert_eq!(held.fresh, world.cfg.rates.fresh_initial);
        assert_eq!(held.prepee, 0);
        drop(world);

        let mut world = World::open(&dir, false).unwrap();
        assert!(world.bits().away);
        assert!(!world.bits().present());
        world.advance(60_000);
        let body = fold(&world.events, &world.cfg.rates).body;
        assert!(world.bits().away);
        assert_eq!(body.fresh, world.cfg.rates.fresh_initial);
        assert_eq!(body.prepee, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn accept_while_away_keeps_the_prompt() {
        let dir = std::env::temp_dir().join(format!("recoup-demo-accept-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut world = World::open(&dir, false).unwrap();
        world.advance(20 * 60_000);
        assert!(world.spoken.as_ref().is_some_and(|r| r.id == "film"));
        world.set_locked(true);
        assert!(world.bits().away);
        world.accept("film", Choice::Ok);
        assert!(!fold(&world.events, &world.cfg.rates).body.repair_film);
        assert!(world.spoken.as_ref().is_some_and(|r| r.id == "film"));
        world.set_locked(false);
        world.set_input(false);
        world.accept("film", Choice::Ok);
        assert!(fold(&world.events, &world.cfg.rates).body.repair_film);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reopen_evolves_stopped_time_as_away() {
        let dir = std::env::temp_dir().join(format!("recoup-demo-clock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut world = World::open(&dir, false).unwrap();
        world.advance(20 * 60_000);
        let at = world.now;
        let before = fold(&world.events, &world.cfg.rates).body.film;
        drop(world);
        let wall = wall_ms() - 120_000;
        fs::write(
            dir.join("clock.json"),
            format!("{{\"at_ms\":{at},\"wall_ms\":{wall}}}\n"),
        )
        .unwrap();
        let world = World::open(&dir, false).unwrap();
        let dt = world.now - at;
        assert!(dt >= 120_000 && dt < 121_000);
        let after = fold(&world.events, &world.cfg.rates).body.film;
        assert_eq!(after, before - 30 * dt / 1_000);
        let mut world = world;
        world.advance(60_000);
        let later = fold(&world.events, &world.cfg.rates).body.film;
        assert!(later > after);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn observe_keeps_sampled_idle() {
        let dir = std::env::temp_dir().join(format!("recoup-demo-live-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut world = World::open(&dir, false).unwrap();
        world.live = true;
        world.observe(1_000, 25_000, true, true, false, false);
        assert_eq!(world.idle_ms, 25_000);
        assert!(!world.bits().active_input);
        assert!(world.bits().present());
        assert!(!world.bits().away);
        world.observe(2_000, 25_000, true, true, true, false);
        assert!(world.bits().locked);
        assert!(world.bits().away);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn complete_uses_the_longest_away_since_the_prompt() {
        let dir = std::env::temp_dir().join(format!("recoup-demo-complete-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut world = World::open(&dir, false).unwrap();
        world.advance(20 * 60_000);
        assert!(world.spoken.as_ref().is_some_and(|r| r.id == "film"));
        let threshold = world.cfg.lines.away_complete_ms;
        let ease = world.cfg.lines.complete_ease;

        world.set_locked(true);
        world.advance(threshold / 2);
        world.set_locked(false);
        world.advance(1_000);
        world.set_locked(true);
        world.advance(threshold / 2);
        let before_short = world.events.len();
        let silt_short = fold(&world.events, &world.cfg.rates).body.silt;
        world.complete_spoken();
        assert_eq!(world.events.len(), before_short);
        assert_eq!(fold(&world.events, &world.cfg.rates).body.silt, silt_short);
        assert!(world.spoken.is_some());
        assert!(world.events.iter().all(|ev| {
            !matches!(
                ev.kind,
                EventKind::Eased { .. } | EventKind::Drank { .. } | EventKind::Voided { .. }
            )
        }));

        world.set_locked(false);
        world.advance(1_000);
        world.set_locked(true);
        world.advance(threshold);
        let silt = fold(&world.events, &world.cfg.rates).body.silt;
        assert!(silt > ease);
        let from = world.events.len();
        world.complete_spoken();
        let eased: Vec<_> = world.events[from..]
            .iter()
            .filter_map(|ev| match &ev.kind {
                EventKind::Eased { channel, amount } => Some((*channel, *amount)),
                _ => None,
            })
            .collect();
        assert_eq!(eased, vec![(recoup_core::Channel::Silt, ease)]);
        assert!(world.events[from..]
            .iter()
            .all(|ev| { !matches!(ev.kind, EventKind::Drank { .. } | EventKind::Voided { .. }) }));
        assert_eq!(fold(&world.events, &world.cfg.rates).body.silt, silt - ease);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn posture_switch_while_film_cools_and_standing_keeps_rising() {
        let dir = std::env::temp_dir().join(format!("recoup-demo-stand-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut world = World::open(&dir, false).unwrap();
        // 30 分钟先让烧屏开口。再走 201 秒，烧屏还在冷却里，坐坨了刚过线。
        world.advance(1_800_000);
        assert!(world.spoken.as_ref().is_some_and(|r| r.id == "film"));
        world.advance(201_000);
        assert!(world.spoken.as_ref().is_some_and(|r| r.id == "posture"));
        assert!(matches!(world.seat, Seat::Sit));
        world.accept("posture", Choice::Ok);
        assert!(matches!(world.seat, Seat::Stand));
        let dipped = fold(&world.events, &world.cfg.rates).body;
        assert!(dipped.silt > 0);
        assert!(world.events.iter().any(|ev| matches!(
            ev.kind,
            EventKind::Eased {
                channel: recoup_core::Channel::Silt,
                ..
            }
        )));
        world.advance(60_000);
        assert!(matches!(world.seat, Seat::Stand));
        let later = fold(&world.events, &world.cfg.rates).body.silt;
        let evolved = recoup_core::evolve(
            &dipped,
            &world.bits(),
            60_000,
            0,
            &world.cfg.rates,
            world.now,
        );
        assert!(world.bits().present());
        assert!(world.bits().active_input);
        assert_eq!(later, evolved.body.silt);
        assert!(later > dipped.silt);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_unlock_does_not_log_drink_or_complete() {
        let dir = std::env::temp_dir().join(format!("recoup-demo-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut world = World::open(&dir, false).unwrap();
        world.advance(20 * 60_000);
        let from = world.events.len();
        world.set_locked(true);
        world.set_locked(false);
        assert!(world.events[from..].iter().all(|ev| {
            !matches!(
                ev.kind,
                EventKind::Drank { .. } | EventKind::Voided { .. } | EventKind::Eased { .. }
            )
        }));
        let _ = fs::remove_dir_all(&dir);
    }
}
