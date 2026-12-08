//! 身体模型的配置。一份 TOML，演进和触发器各读自己的那一段。
//!
//! 文件里的点、毫升、秒在加载时换成毫点、微升、毫秒。

use crate::body::MILLI;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rates {
    pub film_cap: i64,
    pub cramp_cap: i64,
    pub silt_cap: i64,
    pub stuck_cap: i64,
    pub fresh_cap: i64,
    pub prepee_cap: i64,
    pub fresh_initial: i64,
    pub film_rise_per_s: i64,
    pub film_input_mul_num: i64,
    pub film_input_mul_den: i64,
    pub film_fs_mul_num: i64,
    pub film_fs_mul_den: i64,
    pub film_repair_per_s: i64,
    pub film_away_per_s: i64,
    pub cramp_rise_per_s: i64,
    pub cramp_repair_per_s: i64,
    pub cramp_away_per_s: i64,
    pub silt_rise_per_s: i64,
    pub silt_input_extra_per_s: i64,
    pub silt_away_per_s: i64,
    pub stuck_rise_per_s: i64,
    pub stuck_repair_per_s: i64,
    pub stuck_away_per_s: i64,
    pub metab_present_per_s: i64,
    pub metab_away_per_s: i64,
    pub sweat_present_per_s: i64,
    pub sweat_away_per_s: i64,
    pub water_reset_ms: i64,
    pub input_window_ms: i64,
    pub session_gap_ms: i64,
    pub heartbeat_ms: i64,
    pub heartbeat_gap_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lines {
    pub film_line: i64,
    pub film_clear: i64,
    pub cramp_line: i64,
    pub cramp_clear: i64,
    pub silt_line: i64,
    pub stuck_line: i64,
    pub stuck_clear: i64,
    pub fresh_line: i64,
    pub prepee_line: i64,
    pub film_cooldown_ms: i64,
    pub cramp_cooldown_ms: i64,
    /// 姿势插件的冷却。沿用坐坨了原来的这段，没有另起键。
    pub silt_cooldown_ms: i64,
    pub stuck_cooldown_ms: i64,
    /// 水循环一段冷却。占位字段，默认数与原来白水、茶的冷却相同。不进 TOML。
    pub water_cooldown_ms: i64,
    pub sip_micro_ml: i64,
    pub cup_micro_ml: i64,
    pub film_repair_limit_ms: i64,
    pub dismiss_window_ms: i64,
    pub film_on: bool,
    pub cramp_on: bool,
    pub posture_on: bool,
    pub stuck_on: bool,
    pub water_on: bool,
    /// 点切换时坐坨了下降的毫点。占位，键路径未定。
    pub posture_ease: i64,
    /// 离席达标后点完成，坐坨了再降的毫点。其余通道未点名。
    pub complete_ease: i64,
    /// 点完成认的最长连续离席，单位毫秒。占位，键路径未定。
    pub away_complete_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub rates: Rates,
    pub lines: Lines,
}

impl Config {
    /// 数量级对齐身体模型：盯屏大约 20 分钟烧屏过线，亮屏大约 1 小时对焦环过线。
    pub fn builtin() -> Self {
        Self {
            rates: Rates {
                film_cap: 100 * MILLI,
                cramp_cap: 100 * MILLI,
                silt_cap: 100 * MILLI,
                stuck_cap: 100 * MILLI,
                fresh_cap: 2_000 * MILLI,
                prepee_cap: 500 * MILLI,
                fresh_initial: 1_500 * MILLI,
                // 有键鼠时 3/2。34 让 20 分钟的整数切片过 60 点；33 会停在 59.4。
                film_rise_per_s: 34,
                film_input_mul_num: 3,
                film_input_mul_den: 2,
                film_fs_mul_num: 3,
                film_fs_mul_den: 2,
                film_repair_per_s: 1_000,
                film_away_per_s: 30,
                // 大约 60 分钟到 60 点。
                cramp_rise_per_s: 17,
                cramp_repair_per_s: 200,
                cramp_away_per_s: 30,
                silt_rise_per_s: 22,
                silt_input_extra_per_s: 8,
                silt_away_per_s: 30,
                stuck_rise_per_s: 20,
                stuck_repair_per_s: 80,
                stuck_away_per_s: 30,
                // 大约每小时几十毫升。
                metab_present_per_s: 14,
                metab_away_per_s: 7,
                sweat_present_per_s: 8,
                sweat_away_per_s: 0,
                water_reset_ms: 18 * 3_600_000,
                input_window_ms: 20_000,
                session_gap_ms: 30 * 60_000,
                heartbeat_ms: 60_000,
                heartbeat_gap_ms: 180_000,
            },
            lines: Lines {
                film_line: 60 * MILLI,
                film_clear: 20 * MILLI,
                cramp_line: 60 * MILLI,
                cramp_clear: 20 * MILLI,
                silt_line: 60 * MILLI,
                stuck_line: 60 * MILLI,
                stuck_clear: 20 * MILLI,
                fresh_line: 500 * MILLI,
                prepee_line: 300 * MILLI,
                film_cooldown_ms: 10 * 60_000,
                cramp_cooldown_ms: 10 * 60_000,
                silt_cooldown_ms: 10 * 60_000,
                stuck_cooldown_ms: 10 * 60_000,
                water_cooldown_ms: 10 * 60_000,
                sip_micro_ml: 40 * MILLI,
                cup_micro_ml: 200 * MILLI,
                film_repair_limit_ms: 60_000,
                dismiss_window_ms: 12_000,
                film_on: true,
                cramp_on: true,
                posture_on: true,
                stuck_on: true,
                water_on: true,
                posture_ease: 10 * MILLI,
                complete_ease: 10 * MILLI,
                away_complete_ms: 60_000,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    pub message: String,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ConfigError {}

pub fn load_str(text: &str) -> Result<Config, ConfigError> {
    let mut cfg = Config::builtin();
    let doc = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| ConfigError {
            message: format!("TOML 语法错误: {e}"),
        })?;
    let known = known_keys();
    for (key, item) in doc.iter() {
        if !known.iter().any(|k| *k == key) {
            eprintln!("配置警告: 未知键 {key}");
            continue;
        }
        apply(&mut cfg, key, item)?;
    }
    validate(&cfg)?;
    Ok(cfg)
}

fn known_keys() -> &'static [&'static str] {
    &[
        "film_cap",
        "cramp_cap",
        "silt_cap",
        "stuck_cap",
        "fresh_cap_ml",
        "prepee_cap_ml",
        "fresh_initial_ml",
        "film_line",
        "film_clear",
        "cramp_line",
        "cramp_clear",
        "silt_line",
        "stuck_line",
        "stuck_clear",
        "fresh_line_ml",
        "prepee_line_ml",
        "sip_ml",
        "cup_ml",
        "input_window",
        "session_gap",
        "heartbeat",
        "heartbeat_gap",
        "water_reset",
        "film_repair_limit",
        "dismiss_window",
    ]
}

fn apply(cfg: &mut Config, key: &str, item: &toml_edit::Item) -> Result<(), ConfigError> {
    match key {
        "film_cap" => cfg.rates.film_cap = points(item, key)?,
        "cramp_cap" => cfg.rates.cramp_cap = points(item, key)?,
        "silt_cap" => cfg.rates.silt_cap = points(item, key)?,
        "stuck_cap" => cfg.rates.stuck_cap = points(item, key)?,
        "fresh_cap_ml" => cfg.rates.fresh_cap = ml(item, key)?,
        "prepee_cap_ml" => cfg.rates.prepee_cap = ml(item, key)?,
        "fresh_initial_ml" => cfg.rates.fresh_initial = ml(item, key)?,
        "film_line" => cfg.lines.film_line = points(item, key)?,
        "film_clear" => cfg.lines.film_clear = points(item, key)?,
        "cramp_line" => cfg.lines.cramp_line = points(item, key)?,
        "cramp_clear" => cfg.lines.cramp_clear = points(item, key)?,
        "silt_line" => cfg.lines.silt_line = points(item, key)?,
        "stuck_line" => cfg.lines.stuck_line = points(item, key)?,
        "stuck_clear" => cfg.lines.stuck_clear = points(item, key)?,
        "fresh_line_ml" => cfg.lines.fresh_line = ml(item, key)?,
        "prepee_line_ml" => cfg.lines.prepee_line = ml(item, key)?,
        "sip_ml" => cfg.lines.sip_micro_ml = ml(item, key)?,
        "cup_ml" => cfg.lines.cup_micro_ml = ml(item, key)?,
        "input_window" => cfg.rates.input_window_ms = duration_ms(item, key)?,
        "session_gap" => cfg.rates.session_gap_ms = duration_ms(item, key)?,
        "heartbeat" => cfg.rates.heartbeat_ms = duration_ms(item, key)?,
        "heartbeat_gap" => cfg.rates.heartbeat_gap_ms = duration_ms(item, key)?,
        "water_reset" => cfg.rates.water_reset_ms = duration_ms(item, key)?,
        "film_repair_limit" => cfg.lines.film_repair_limit_ms = duration_ms(item, key)?,
        "dismiss_window" => cfg.lines.dismiss_window_ms = duration_ms(item, key)?,
        _ => {}
    }
    Ok(())
}

fn points(item: &toml_edit::Item, key: &str) -> Result<i64, ConfigError> {
    let n = item
        .as_float()
        .or_else(|| item.as_integer().map(|i| i as f64));
    match n {
        Some(v) if v > 0.0 => Ok((v * MILLI as f64).round() as i64),
        _ => Err(ConfigError {
            message: format!("{key} 必须是正数，单位是点"),
        }),
    }
}

fn ml(item: &toml_edit::Item, key: &str) -> Result<i64, ConfigError> {
    let n = item
        .as_float()
        .or_else(|| item.as_integer().map(|i| i as f64));
    match n {
        Some(v) if v > 0.0 => Ok((v * MILLI as f64).round() as i64),
        _ => Err(ConfigError {
            message: format!("{key} 必须是正数，单位是毫升"),
        }),
    }
}

fn duration_ms(item: &toml_edit::Item, key: &str) -> Result<i64, ConfigError> {
    let Some(raw) = item.as_str() else {
        return Err(ConfigError {
            message: format!("{key} 必须是时长，例如 \"20s\" 或 \"30m\""),
        });
    };
    parse_duration_ms(raw).map_err(|m| ConfigError {
        message: format!("{key}: {m}"),
    })
}

fn parse_duration_ms(raw: &str) -> Result<i64, String> {
    let mut total = 0i64;
    let mut num = String::new();
    let mut saw = false;
    for c in raw.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: i64 = num
            .parse()
            .map_err(|_| "时长里的数字读不出来".to_string())?;
        num.clear();
        let unit = match c {
            's' => 1_000,
            'm' => 60_000,
            'h' => 3_600_000,
            _ => return Err("时长只接受 s、m、h".into()),
        };
        total = total.saturating_add(n.saturating_mul(unit));
        saw = true;
    }
    if !saw || !num.is_empty() {
        return Err("写成 \"20s\"、\"30m\" 或 \"18h\"".into());
    }
    if total <= 0 {
        return Err("时长必须大于 0".into());
    }
    Ok(total)
}

pub fn validate(cfg: &Config) -> Result<(), ConfigError> {
    check_band(
        "film",
        cfg.lines.film_clear,
        cfg.lines.film_line,
        cfg.rates.film_cap,
    )?;
    check_band(
        "cramp",
        cfg.lines.cramp_clear,
        cfg.lines.cramp_line,
        cfg.rates.cramp_cap,
    )?;
    check_band(
        "stuck",
        cfg.lines.stuck_clear,
        cfg.lines.stuck_line,
        cfg.rates.stuck_cap,
    )?;
    check_line("silt", cfg.lines.silt_line, cfg.rates.silt_cap)?;
    check_line("fresh", cfg.lines.fresh_line, cfg.rates.fresh_cap)?;
    check_line("prepee", cfg.lines.prepee_line, cfg.rates.prepee_cap)?;
    if !(0 < cfg.rates.input_window_ms
        && cfg.rates.input_window_ms < cfg.rates.session_gap_ms
        && cfg.rates.session_gap_ms < cfg.rates.water_reset_ms)
    {
        return Err(ConfigError {
            message: "需要 0 < input_window < session_gap < water_reset".into(),
        });
    }
    if !(0 < cfg.rates.heartbeat_ms && cfg.rates.heartbeat_ms < cfg.rates.heartbeat_gap_ms) {
        return Err(ConfigError {
            message: "需要 0 < heartbeat < heartbeat_gap".into(),
        });
    }
    if cfg.rates.fresh_initial <= 0 || cfg.rates.fresh_initial > cfg.rates.fresh_cap {
        return Err(ConfigError {
            message: "fresh_initial_ml 必须大于 0 且不超过 fresh_cap_ml".into(),
        });
    }
    Ok(())
}

fn check_band(name: &str, clear: i64, line: i64, cap: i64) -> Result<(), ConfigError> {
    if 0 < clear && clear < line && line < cap {
        Ok(())
    } else {
        Err(ConfigError {
            message: format!("{name} 需要 0 < clear < line < cap"),
        })
    }
}

fn check_line(name: &str, line: i64, cap: i64) -> Result<(), ConfigError> {
    if 0 < line && line < cap {
        Ok(())
    } else {
        Err(ConfigError {
            message: format!("{name} 需要 0 < line < cap"),
        })
    }
}
