//! 身体。点以毫点存储，毫升以微升存储。

use serde::{Deserialize, Serialize};

use crate::config::Rates;

pub const MILLI: i64 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Film,
    Cramp,
    Silt,
    Stuck,
    Fresh,
    Prepee,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Rise,
    Repair,
    Away,
    Metab,
    Sweat,
    Drink,
    Void,
    WaterReset,
    Ease,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pulse {
    pub at_ms: i64,
    pub channel: Channel,
    pub before: i64,
    pub after: i64,
    pub reason: Reason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Body {
    pub film: i64,
    pub cramp: i64,
    pub silt: i64,
    pub stuck: i64,
    pub fresh: i64,
    pub prepee: i64,
    pub repair_film: bool,
    pub repair_cramp: bool,
    pub repair_stuck: bool,
}

impl Body {
    pub fn new(rates: &Rates) -> Self {
        Self {
            film: 0,
            cramp: 0,
            silt: 0,
            stuck: 0,
            fresh: rates.fresh_initial,
            prepee: 0,
            repair_film: false,
            repair_cramp: false,
            repair_stuck: false,
        }
    }

    pub fn clear_repair(&mut self) {
        self.repair_film = false;
        self.repair_cramp = false;
        self.repair_stuck = false;
    }

    pub fn get(&self, channel: Channel) -> i64 {
        match channel {
            Channel::Film => self.film,
            Channel::Cramp => self.cramp,
            Channel::Silt => self.silt,
            Channel::Stuck => self.stuck,
            Channel::Fresh => self.fresh,
            Channel::Prepee => self.prepee,
        }
    }
}
