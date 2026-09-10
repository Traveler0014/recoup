//! S2 的验收：配置加载的每一条规则都要有一个非法样本，并且**错误里必须带位置**。
//!
//! 为什么这么写：纯文件配置工具的可编辑性全靠"错在哪一行"。
//! 一条规则一个用例，避免"改坏了 A 规则却让 B 用例变红"。

use recoup_core::config::{
    self, apply_cli, default_breaks, default_config_toml, dump_effective, load_file, load_str,
    render, Severity, Source, Value,
};
use std::path::PathBuf;

/// 找到某个键路径上的第一条诊断。
fn diag<'a>(l: &'a config::Loaded, path: &str) -> &'a config::Diagnostic {
    l.diagnostics
        .iter()
        .find(|d| d.path == path)
        .unwrap_or_else(|| {
            panic!(
                "没有 {path} 的诊断；实际：{:?}",
                l.diagnostics
                    .iter()
                    .map(|d| d.path.clone())
                    .collect::<Vec<_>>()
            )
        })
}

/// 断言诊断带 `文件:行:列`（这是 S2 的硬要求）。
fn assert_located(d: &config::Diagnostic, file: &str, line: usize) {
    assert_eq!(d.file.as_deref(), Some(file), "{d:?}");
    assert_eq!(d.line, Some(line), "行号不对：{d:?}");
    assert!(d.col.is_some(), "列号缺失：{d:?}");
    assert!(!d.help.is_empty(), "诊断必须有第二行\"期望\"：{d:?}");
    let rendered = d.render();
    assert!(
        rendered.starts_with(&format!("{file}:{line}:")),
        "渲染格式必须是 <file>:<line>:<col>：{rendered}"
    );
}

// ---------------------------------------------------------------- 正常路径

#[test]
fn init_template_reloads_with_zero_errors_and_zero_warnings() {
    // `config init` 的产物必须是最干净的一份配置——它是用户第一次看到的东西。
    let text = default_config_toml();
    let l = load_str("builtin.toml", &text);
    assert_eq!(
        (l.errors(), l.warnings()),
        (0, 0),
        "模板自身不干净：\n{}\n---- 诊断 ----\n{}",
        text,
        l.render_diagnostics()
    );
    assert_eq!(l.config.breaks.len(), 3);
    assert_eq!(l.config.ledger.debt_cap_s, 300);
}

#[test]
fn defaults_apply_when_file_is_absent() {
    let l = load_str("empty.toml", "");
    assert_eq!(l.errors(), 0);
    assert_eq!(l.config.ledger.base_interval_s, 1800);
    assert_eq!(l.config.general.theme_ready_timeout_ms, 800);
    assert!(render::is_builtin(&l.effective["ledger.debt_cap"]));
}

#[test]
fn missing_file_falls_back_to_defaults_with_a_hint() {
    let l = load_file(&PathBuf::from("/nonexistent/recoup/config.toml"));
    assert_eq!(l.errors(), 0);
    assert_eq!(l.warnings(), 1);
    let d = diag(&l, "<文件>");
    assert!(d.help.contains("config init"), "{d:?}");
    assert_eq!(l.config.ledger.debt_cap_s, 300);
}

#[test]
fn user_value_overrides_builtin_and_tracks_source() {
    let text = "[ledger]\ndebt_cap = \"7m\"\n";
    let l = load_str("conf.toml", text);
    assert_eq!(l.errors(), 0);
    let e = &l.effective["ledger.debt_cap"];
    assert_eq!(e.value, Value::Duration(420_000));
    assert_eq!(e.source, Source::User("conf.toml".into()));
    assert_eq!(e.line, Some(2));
    // 没写的键仍是内置默认
    assert_eq!(l.effective["ledger.base_interval"].source, Source::Builtin);
    assert_eq!(l.config.ledger.debt_cap_s, 420);
}

#[test]
fn cli_override_beats_file() {
    let mut l = load_str("conf.toml", "[ledger]\ndebt_cap = \"7m\"\n");
    apply_cli(
        &mut l,
        &[("ledger.debt_cap".into(), Value::Duration(60_000))],
    );
    assert_eq!(l.effective["ledger.debt_cap"].source, Source::Cli);
    assert_eq!(l.config.ledger.debt_cap_s, 60);
}

#[test]
fn free_sections_do_not_produce_unknown_key_noise() {
    let text = r#"
[themes.starlit]
kind = "html"
entry = "index.html"
params = { exposure = 1.0, frame = "porthole" }

[transitions.iris]
feather = 0.18
"#;
    let l = load_str("conf.toml", text);
    assert_eq!(l.warnings(), 0, "{}", l.render_diagnostics());
    assert_eq!(l.config.themes["starlit"].kind, "html");
    assert_eq!(
        l.config.themes["starlit"].params["exposure"],
        Value::Float(1.0)
    );
    assert_eq!(
        l.config.themes["starlit"].params["frame"],
        Value::Str("porthole".into())
    );
}

#[test]
fn inline_table_form_of_when_is_accepted() {
    let text = r#"
[[breaks]]
tier = "short"
when = { work_continuous = "50m" }
duration = "90s"
"#;
    let l = load_str("conf.toml", text);
    assert_eq!(l.errors(), 0, "{}", l.render_diagnostics());
    let b = &l.config.breaks[0];
    assert_eq!(b.when.work_continuous_ms, Some(50 * 60_000));
    assert_eq!(b.duration_ms, 90_000);
}

// ---------------------------------------------------------------- 非法样本

#[test]
fn unknown_key_warns_with_location() {
    let text = "[ledger]\ndebt_max = \"2h\"\n";
    let l = load_str("conf.toml", text);
    assert_eq!(l.errors(), 0);
    let d = diag(&l, "ledger.debt_max");
    assert_eq!(d.severity, Severity::Warning);
    assert_located(d, "conf.toml", 2);
    assert_eq!(l.exit_code(true), 1, "--strict 下 warning 是退出码 1");
}

#[test]
fn type_error_is_fatal_and_located() {
    let text = "[ledger]\ndebt_cap = true\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "ledger.debt_cap");
    assert_eq!(d.severity, Severity::Error);
    assert_located(d, "conf.toml", 2);
    assert_eq!(l.exit_code(false), 2);
    // 出错时该键退回默认，其余配置仍然可用
    assert_eq!(l.config.ledger.debt_cap_s, 300);
}

#[test]
fn bare_number_duration_is_rejected() {
    let text = "[ledger]\nbase_interval = 30\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "ledger.base_interval");
    assert_eq!(d.severity, Severity::Error);
    assert!(d.help.contains("没有单位"), "{d:?}");
}

#[test]
fn milliseconds_are_rejected_outside_transitions() {
    let text = "[ledger]\ndebt_cap = \"800ms\"\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "ledger.debt_cap");
    assert_eq!(d.severity, Severity::Error);
    assert!(d.help.contains("毫秒"), "{d:?}");
    // 过场参数（DurationMs）则允许
    let ok = load_str("conf.toml", "[general]\ntheme_ready_timeout = \"800ms\"\n");
    assert_eq!(ok.errors(), 0, "{}", ok.render_diagnostics());
}

#[test]
fn enum_violation_is_fatal() {
    let text = "[[breaks]]\ntier = \"micro\"\nenforce = \"kiosk\"\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "breaks[0].enforce");
    assert_eq!(d.severity, Severity::Error);
    assert!(d.help.contains("none"), "{d:?}");
}

#[test]
fn duplicate_tier_is_fatal() {
    let text = r#"
[[breaks]]
tier = "micro"
[[breaks]]
tier = "micro"
"#;
    let l = load_str("conf.toml", text);
    let d = diag(&l, "breaks[1].tier");
    assert_eq!(d.severity, Severity::Error);
    assert!(d.message.contains("重复"), "{d:?}");
}

#[test]
fn min_duration_over_duration_is_fatal() {
    let text = "[[breaks]]\ntier = \"short\"\nduration = \"30s\"\nmin_duration = \"60s\"\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "breaks[0].min_duration");
    assert_eq!(d.severity, Severity::Error);
}

#[test]
fn require_away_over_duration_is_fatal() {
    let text = "[[breaks]]\ntier = \"long\"\nduration = \"5m\"\nrequire_away = \"9m\"\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "breaks[0].require_away");
    assert_eq!(d.severity, Severity::Error);
}

#[test]
fn unknown_theme_reference_is_fatal() {
    let text = "[[breaks]]\ntier = \"short\"\npresent = \"nosuchtheme\"\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "breaks[0].present");
    assert_eq!(d.severity, Severity::Error);
    assert!(d.help.contains("themes.nosuchtheme"), "{d:?}");
}

#[test]
fn unknown_transition_is_fatal() {
    let text = "[[breaks]]\ntier = \"short\"\ntransition_in = \"wipe\"\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "breaks[0].transition_in");
    assert_eq!(d.severity, Severity::Error);
    assert!(d.help.contains("iris"), "{d:?}");
}

#[test]
fn empty_reasons_is_fatal() {
    let text = "[interaction]\nreasons = []\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "interaction.reasons");
    assert_eq!(d.severity, Severity::Error);
    assert!(d.help.contains("跳过"), "{d:?}");
}

#[test]
fn duplicate_reasons_is_fatal() {
    let text = "[interaction]\nreasons = [\"开会\", \"开会\"]\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "interaction.reasons");
    assert_eq!(d.severity, Severity::Error);
    assert!(d.message.contains("重复"), "{d:?}");
}

#[test]
fn skip_reason_policy_format_is_checked() {
    let bad = load_str("conf.toml", "[interaction]\nskip_reason = \"sometimes\"\n");
    assert_eq!(
        diag(&bad, "interaction.skip_reason").severity,
        Severity::Error
    );
    for good in ["always", "off", "after:3"] {
        let l = load_str(
            "conf.toml",
            &format!("[interaction]\nskip_reason = \"{good}\"\n"),
        );
        assert_eq!(l.errors(), 0, "{good} 应该合法：{}", l.render_diagnostics());
    }
}

#[test]
fn unknown_away_signal_is_fatal() {
    let text = "[inputs]\naway = [\"loud_noises\"]\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "inputs.away");
    assert_eq!(d.severity, Severity::Error);
    assert!(d.help.contains("session_locked"), "{d:?}");
}

#[test]
fn empty_away_list_warns_but_loads() {
    let text = "[inputs]\naway = []\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "inputs.away");
    assert_eq!(d.severity, Severity::Warning);
    assert!(d.help.contains("away"), "{d:?}");
    assert_eq!(l.errors(), 0);
}

#[test]
fn debt_cap_bigger_than_one_long_break_warns() {
    // 这是"跨字段校验"的第一个用例：配出一个永远还不清的账。
    let text = "[ledger]\ndebt_cap = \"2h\"\n\n[[breaks]]\ntier = \"long\"\nduration = \"5m\"\nrequire_away = \"4m\"\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "ledger.debt_cap");
    assert_eq!(d.severity, Severity::Warning);
    assert!(d.help.contains("永远还不清"), "{d:?}");
    // 调小之后就没有警告了
    let ok = load_str(
        "conf.toml",
        "[ledger]\ndebt_cap = \"4m\"\n\n[[breaks]]\ntier = \"long\"\nduration = \"5m\"\nrequire_away = \"4m\"\n",
    );
    assert_eq!(ok.warnings(), 0, "{}", ok.render_diagnostics());
}

#[test]
fn away_tier_accepting_idle_warns() {
    let text = "[[breaks]]\ntier = \"long\"\nenforce = \"away\"\naccepts_idle = true\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "breaks[0].accepts_idle");
    assert_eq!(d.severity, Severity::Warning);
}

#[test]
fn syntax_error_is_reported_with_position_and_defaults_still_load() {
    let text = "[ledger\ndebt_cap = \"5m\"\n";
    let l = load_str("conf.toml", text);
    assert_eq!(l.errors(), 1);
    let d = &l.diagnostics[0];
    assert!(d.path == "<文件>");
    assert_located(d, "conf.toml", 1);
    assert_eq!(l.config.ledger.debt_cap_s, 300, "语法错也要给一份可用配置");
}

// ---------------------------------------------------------------- 输出格式

#[test]
fn check_report_lists_values_with_sources() {
    let l = load_str("conf.toml", "[ledger]\ndebt_cap = \"7m\"\n");
    let report = render::check_report(&l);
    assert!(report.contains("配置来源：conf.toml"));
    assert!(report.contains("ledger.debt_cap"));
    assert!(report.contains("用户配置 conf.toml"));
    assert!(report.contains("内置默认"));
}

#[test]
fn dump_effective_is_reloadable() {
    let l = load_str("conf.toml", "[ledger]\ndebt_cap = \"7m\"\n");
    let dumped = dump_effective(&l);
    let again = load_str("dumped.toml", &dumped);
    assert_eq!(
        again.errors(),
        0,
        "dump 必须可回读：\n{dumped}\n{}",
        again.render_diagnostics()
    );
    assert_eq!(again.config.ledger.debt_cap_s, 420);
    assert_eq!(again.config.breaks.len(), 3);
}

#[test]
fn default_breaks_match_the_ledger_defaults() {
    // 配置默认值不能和账本默认值漂移（两处真相就一定会漂）
    let d = recoup_core::LedgerPolicy::default();
    let b = default_breaks();
    let long = b
        .iter()
        .find(|x| x.tier == recoup_core::Tier::Long)
        .unwrap();
    assert_eq!(long.require_away_ms, d.tiers.long.require_away_s * 1000);
    assert_eq!(long.duration_ms, d.tiers.long.planned_s * 1000);
    assert_eq!(long.accepts_idle, d.tiers.long.accepts_idle);
    let micro = b
        .iter()
        .find(|x| x.tier == recoup_core::Tier::Micro)
        .unwrap();
    assert_eq!(micro.min_credit_ms, d.tiers.micro.min_credit_s * 1000);
}

// ---------------------------------------------------------------- 2026-09-10 裁定 a/b

#[test]
fn downrank_is_gone() {
    // 这个键没有消费者，留着最坏：用户往里加东西会以为生效了。
    let l = load_str("conf.toml", "[inputs]\ndownrank = [\"fullscreen_video\"]\n");
    let d = diag(&l, "inputs.downrank");
    assert_eq!(d.severity, Severity::Warning, "未知键只警告");
    assert!(d.message.contains("未知配置键"), "{d:?}");
}

#[test]
fn strong_signals_cannot_be_suppression_reasons() {
    for sig in ["session_locked", "display_off", "idle"] {
        let l = load_str("conf.toml", &format!("[inputs]\nsuppress = [\"{sig}\"]\n"));
        let d = diag(&l, "inputs.suppress");
        assert_eq!(d.severity, Severity::Error, "{sig} 不该能当抑制原因");
        assert!(d.help.contains("别打扰"), "{d:?}");
    }
}

#[test]
fn unknown_suppression_reason_is_fatal() {
    let l = load_str("conf.toml", "[inputs]\nsuppress = [\"loud_noises\"]\n");
    let d = diag(&l, "inputs.suppress");
    assert_eq!(d.severity, Severity::Error);
    assert!(d.help.contains("fullscreen"), "{d:?}");
}

#[test]
fn weak_signal_cannot_be_a_strong_away_signal() {
    let l = load_str("conf.toml", "[inputs]\naway = [\"fullscreen_video\"]\n");
    let d = diag(&l, "inputs.away");
    assert_eq!(d.severity, Severity::Error);
    assert!(d.message.contains("不是强信号"), "{d:?}");
}

#[test]
fn debt_over_beyond_debt_cap_warns() {
    let text = "[ledger]\ndebt_cap = \"5m\"\n\n[[breaks]]\ntier = \"long\"\nwhen = { debt_over = \"2h\" }\n";
    let l = load_str("conf.toml", text);
    let d = diag(&l, "breaks[0].when.debt_over");
    assert_eq!(d.severity, Severity::Warning);
    assert!(d.message.contains("永远触发不了"), "{d:?}");
}

#[test]
fn carry_over_defaults_to_false() {
    let l = load_str("empty.toml", "");
    assert!(!l.config.ledger.carry_over, "睡眠是终极休息，默认不结转");
}

#[test]
fn session_gap_is_configurable() {
    let l = load_str("conf.toml", "[inputs]\nsession_gap = \"45m\"\n");
    assert_eq!(l.errors(), 0, "{}", l.render_diagnostics());
    assert_eq!(l.config.inputs.session_gap_ms, 45 * 60_000);
    let d = load_str("empty.toml", "");
    assert_eq!(d.config.inputs.session_gap_ms, 30 * 60_000, "默认 30 分钟");
}
