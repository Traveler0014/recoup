//! 时长字面量：`"30s" | "5m" | "2h" | "1h30m" | "800ms"`。
//!
//! 职责：把配置里写给人看的时长串解析成毫秒。
//!
//! 关键决策与为什么：
//! - **裸数字直接报错**（`30` 是秒还是分钟？）。配置文件最常见的歧义就是单位，
//!   宁可报错让人补一个字母，也不猜。
//! - **毫秒只在过场参数里允许**（`allow_ms`）。`debt_cap = "800ms"` 是笔误的放大版，
//!   而 `transition_in.close = "800ms"` 是正常需求。
//! - 返回毫秒而不是 `std::time::Duration`：账本全程用毫秒整数，少一层转换。
//!
//! 契约：`parse_duration` 不 panic；`1h30m` 这类复合写法按段累加。
//! 参见 docs/explanation/decisions.md「主题与配置」。

/// 解析失败的原因 + 一句可执行的提示（直接进诊断的第二行）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DurationError {
    pub reason: String,
    pub help: String,
}

impl std::fmt::Display for DurationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.reason)
    }
}

impl std::error::Error for DurationError {}

fn err(reason: impl Into<String>, help: impl Into<String>) -> DurationError {
    DurationError {
        reason: reason.into(),
        help: help.into(),
    }
}

const HELP: &str = "写成 \"30s\" / \"5m\" / \"2h\" / \"1h30m\"（毫秒只允许用在过场参数上）";

/// 把时长串解析成毫秒。`allow_ms` 决定 `ms` 单位是否合法。
pub fn parse_duration(raw: &str, allow_ms: bool) -> Result<i64, DurationError> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(err("时长为空", HELP));
    }
    let mut total_ms: i64 = 0;
    let mut num: Option<i64> = None;
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            let d = c as i64 - '0' as i64;
            num = Some(num.unwrap_or(0).saturating_mul(10).saturating_add(d));
            continue;
        }
        let n = num.take().ok_or_else(|| {
            err(
                format!("单位 `{c}` 前面缺少数字"),
                "每一段都要是 数字+单位，例如 \"1h30m\"",
            )
        })?;
        let mut unit = String::from(c);
        // `ms` 是唯一的两字符单位
        if c == 'm' && chars.peek() == Some(&'s') {
            chars.next();
            unit.push('s');
        }
        let factor: i64 = match unit.as_str() {
            "h" => 3_600_000,
            "m" => 60_000,
            "s" => 1_000,
            "ms" => {
                if !allow_ms {
                    return Err(err(
                        "这里不允许毫秒",
                        "把 `ms` 换成 `s`（毫秒只允许出现在过场参数里）",
                    ));
                }
                1
            }
            other => {
                return Err(err(
                    format!("未知单位 `{other}`"),
                    "可用单位：ms（仅过场）/ s / m / h",
                ))
            }
        };
        total_ms = total_ms.saturating_add(n.saturating_mul(factor));
    }

    if let Some(n) = num {
        return Err(err(
            format!("`{n}` 没有单位"),
            format!("补一个单位，例如 \"{n}s\" 或 \"{n}m\""),
        ));
    }
    Ok(total_ms)
}

/// 把毫秒渲染回时长串（`--dump-effective` / `config init` 用，必须是可回读的）。
pub fn format_duration(ms: i64) -> String {
    if ms <= 0 {
        return "0s".to_string();
    }
    if ms % 3_600_000 == 0 {
        return format!("{}h", ms / 3_600_000);
    }
    if ms % 60_000 == 0 {
        return format!("{}m", ms / 60_000);
    }
    if ms % 1_000 == 0 {
        return format!("{}s", ms / 1_000);
    }
    format!("{ms}ms")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_documented_forms() {
        assert_eq!(parse_duration("30s", false).unwrap(), 30_000);
        assert_eq!(parse_duration("5m", false).unwrap(), 300_000);
        assert_eq!(parse_duration("2h", false).unwrap(), 7_200_000);
        assert_eq!(parse_duration("1h30m", false).unwrap(), 5_400_000);
        assert_eq!(parse_duration("800ms", true).unwrap(), 800);
        assert_eq!(parse_duration(" 15s ", false).unwrap(), 15_000);
    }

    #[test]
    fn bare_number_is_an_error() {
        let e = parse_duration("30", false).unwrap_err();
        assert!(e.reason.contains("没有单位"), "{e:?}");
        assert!(e.help.contains("\"30s\""), "提示要给出可照抄的写法");
    }

    #[test]
    fn unknown_unit_is_an_error() {
        let e = parse_duration("30x", false).unwrap_err();
        assert!(e.reason.contains("未知单位"), "{e:?}");
    }

    #[test]
    fn ms_is_only_allowed_where_permitted() {
        assert!(parse_duration("800ms", false).is_err());
        assert!(parse_duration("800ms", true).is_ok());
    }

    #[test]
    fn empty_and_dangling_are_errors() {
        assert!(parse_duration("", false).is_err());
        assert!(parse_duration("m", false).is_err(), "单位前必须有数字");
        assert!(
            parse_duration("1h30", false).is_err(),
            "尾巴上的裸数字也要报错"
        );
    }

    #[test]
    fn formats_round_trip() {
        for (ms, want) in [
            (30_000, "30s"),
            (300_000, "5m"),
            (7_200_000, "2h"),
            (800, "800ms"),
        ] {
            let s = format_duration(ms);
            assert_eq!(s, want);
            assert_eq!(parse_duration(&s, true).unwrap(), ms);
        }
    }
}
