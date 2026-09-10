//! 配置渲染：`config init` 的带注释模板、`--dump-effective` 的可回读 TOML、
//! 以及 `config check` 的人读报告。
//!
//! 职责：把 schema 与生效表变成文本。纯函数，不碰文件系统（写文件是 app 层的事）。
//!
//! 关键决策与为什么：
//! - `init` 的模板**由 schema 生成**而不是手写：加了字段就自动出现在模板里，
//!   不会出现"文档/模板/代码"三份真相。这是"纯文件配置"能不能被人接受的关键。
//! - `--dump-effective` 输出**可回读**的 TOML（真值 + 来源注释）：用户拿它报 bug，
//!   维护者拿它复现——比截图强。
//!
//! 契约：`default_config_toml()` 的输出重新喂给 `load_str` 必须是 0 error、0 warning。
//! 参见 docs/THEME-AND-CONFIG.md §5。

use std::collections::BTreeMap;

use super::schema::{Node, ROOT};
use super::{Config, Effective, Loaded, Source, Value};

/// 生成一份带注释的默认配置（`recoup config init`）。
pub fn default_config_toml() -> String {
    let mut out = String::new();
    out.push_str("# 喘息 / Recoup 配置\n");
    out.push_str("# 由 `recoup config init` 从 schema 生成；改完运行 `recoup config check`。\n");
    out.push_str(
        "# 时长写法：\"30s\" / \"5m\" / \"2h\" / \"1h30m\"（毫秒只允许出现在过场参数上）\n\n",
    );
    render_table(ROOT, "", &mut out);
    out.push_str(&render_default_breaks());
    out
}

fn render_table(fields: &'static [(&'static str, &'static Node)], prefix: &str, out: &mut String) {
    // 先渲染叶子，再把子表递归——这样 TOML 的段顺序自然正确。
    let mut subs: Vec<(&'static str, &'static Node)> = Vec::new();
    for (name, node) in fields {
        match node {
            Node::Leaf { default, doc, .. } => {
                out.push_str(&format!("# {doc}\n"));
                out.push_str(&format!("{name} = {}\n", default().to_toml()));
            }
            Node::Table(_) | Node::TableOpen(_) | Node::ArrayOfTables(_) | Node::Free(_) => {
                subs.push((name, node))
            }
        }
    }
    for (name, node) in subs {
        let path = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}.{name}")
        };
        match node {
            Node::Table(sub) => {
                out.push_str(&format!("\n[{path}]\n"));
                render_table(sub, &path, out);
            }
            Node::TableOpen(sub) => {
                out.push_str(&format!("\n[{path}]\n"));
                render_table(sub, &path, out);
                out.push_str("# 本节其余键自由接受（属于各过场自己的参数）\n");
            }
            Node::ArrayOfTables(_) => {
                // [[breaks]] 由 render_default_breaks 负责（默认三层）
            }
            Node::Free(doc) => {
                out.push_str(&format!(
                    "\n# [{path}] —— {doc}；内容不受 schema 校验（自由结构）\n"
                ));
            }
            Node::Leaf { .. } => {}
        }
    }
}

fn render_default_breaks() -> String {
    let mut out = String::new();
    for b in super::default_breaks() {
        out.push_str("\n[[breaks]]\n");
        out.push_str(&format!("tier = \"{}\"\n", b.tier.as_str()));
        // 用内联表：TOML 的表是位置性的，写成 [breaks.when] 会把后面的键吞进去
        out.push_str("# 触发条件（四选一，可组合）\n");
        let mut when: Vec<String> = Vec::new();
        if let Some(v) = b.when.every_ms {
            when.push(format!("every = \"{}\"", super::format_duration(v)));
        }
        if let Some(v) = b.when.work_continuous_ms {
            when.push(format!(
                "work_continuous = \"{}\"",
                super::format_duration(v)
            ));
        }
        if let Some(v) = b.when.debt_over_ms {
            when.push(format!("debt_over = \"{}\"", super::format_duration(v)));
        }
        if b.when.natural_pause {
            when.push("natural_pause = true".to_string());
        }
        out.push_str(&format!("when = {{ {} }}\n", when.join(", ")));
        out.push_str(&format!(
            "duration = \"{}\"\n",
            super::format_duration(b.duration_ms)
        ));
        out.push_str(&format!(
            "min_duration = \"{}\"\n",
            super::format_duration(b.min_ms)
        ));
        out.push_str(&format!("enforce = \"{}\"\n", enforce_str(b.enforce)));
        out.push_str(&format!("accepts_idle = {}\n", b.accepts_idle));
        out.push_str(&format!(
            "min_credit = \"{}\"\n",
            super::format_duration(b.min_credit_ms)
        ));
        out.push_str(&format!(
            "require_away = \"{}\"\n",
            super::format_duration(b.require_away_ms)
        ));
        out.push_str(&format!("present = \"{}\"\n", b.present));
        out.push_str(&format!("transition_in = \"{}\"\n", b.transition_in));
        out.push_str(&format!("transition_out = \"{}\"\n", b.transition_out));
        if let Some((prompt, goal)) = b.hydrate {
            out.push_str(&format!(
                "[breaks.hydrate]\nprompt = {prompt}\ngoal = {goal}\n"
            ));
        }
    }
    out
}

fn enforce_str(e: crate::event::Enforce) -> &'static str {
    match e {
        crate::event::Enforce::None => "none",
        crate::event::Enforce::HoldKey => "hold_key",
        crate::event::Enforce::Away => "away",
    }
}

/// `--dump-effective`：当前生效值 + 来源注释，可回读。
pub fn dump_effective(loaded: &Loaded) -> String {
    let mut out = String::new();
    out.push_str(&format!("# 生效配置（来源：{}）\n", loaded.origin));
    out.push_str(
        "# 每一行都来自\"内置默认 / 用户配置 / 命令行\"之一；本文件可直接作为 config.toml\n\n",
    );
    for (path, e) in &loaded.effective {
        // 数组表的项单独渲染（见下）
        if path.starts_with("breaks[") {
            continue;
        }
        out.push_str(&format!(
            "# {}\n{} = {}\n",
            e.source.label(),
            path,
            e.value.to_toml()
        ));
    }
    for b in &loaded.config.breaks {
        out.push_str(&format!("\n[[breaks]]\ntier = \"{}\"\n", b.tier.as_str()));
        out.push_str(&format!(
            "duration = \"{}\"\nmin_duration = \"{}\"\nenforce = \"{}\"\naccepts_idle = {}\nmin_credit = \"{}\"\nrequire_away = \"{}\"\npresent = \"{}\"\ntransition_in = \"{}\"\ntransition_out = \"{}\"\n",
            super::format_duration(b.duration_ms),
            super::format_duration(b.min_ms),
            enforce_str(b.enforce),
            b.accepts_idle,
            super::format_duration(b.min_credit_ms),
            super::format_duration(b.require_away_ms),
            b.present,
            b.transition_in,
            b.transition_out,
        ));
        let mut when: Vec<String> = Vec::new();
        if let Some(v) = b.when.every_ms {
            when.push(format!("every = \"{}\"", super::format_duration(v)));
        }
        if let Some(v) = b.when.work_continuous_ms {
            when.push(format!(
                "work_continuous = \"{}\"",
                super::format_duration(v)
            ));
        }
        if let Some(v) = b.when.debt_over_ms {
            when.push(format!("debt_over = \"{}\"", super::format_duration(v)));
        }
        if b.when.natural_pause {
            when.push("natural_pause = true".to_string());
        }
        out.push_str(&format!("when = {{ {} }}\n", when.join(", ")));
    }
    out
}

/// `config check` 的人读表格：每个键的生效值 + 来源。
pub fn check_report(loaded: &Loaded) -> String {
    let mut out = String::new();
    out.push_str(&format!("配置来源：{}\n", loaded.origin));
    out.push_str(&format!(
        "{} 个键，{} 个错误，{} 个警告\n\n",
        loaded.effective.len(),
        loaded.errors(),
        loaded.warnings()
    ));
    let mut groups: BTreeMap<String, Vec<(&String, &Effective)>> = BTreeMap::new();
    for (path, e) in &loaded.effective {
        let section = path.split('.').next().unwrap_or("").to_string();
        groups.entry(section).or_default().push((path, e));
    }
    for (section, items) in groups {
        out.push_str(&format!("[{section}]\n"));
        for (path, e) in items {
            out.push_str(&format!(
                "  {:<38} {:<28} ({})\n",
                path,
                e.value.to_toml(),
                e.source.label()
            ));
        }
    }
    if !loaded.diagnostics.is_empty() {
        out.push_str("\n诊断：\n");
        out.push_str(&loaded.render_diagnostics());
        out.push('\n');
    }
    out
}

/// 给 `Loaded` 里的某个键取值（app 层读配置用；同时暴露来源）。
pub fn effective_of<'a>(loaded: &'a Loaded, path: &str) -> Option<&'a Effective> {
    loaded.effective.get(path)
}

/// 把 `Value` 转成给用户看的一行（诊断与 check 报告用）。
pub fn value_summary(v: &Value) -> String {
    v.to_toml()
}

/// 供 app 层判断"是否是内置默认"（例如托盘点出"你的配置在哪"）。
pub fn is_builtin(e: &Effective) -> bool {
    e.source == Source::Builtin
}

/// 方便测试与 app：把 `Config` 里的关键字段做个摘要。
pub fn config_summary(c: &Config) -> String {
    format!(
        "ledger: debt_cap={}s accrue={}/{} repay={}/{} carry_over={}\nbreaks: {}\ninputs: away={:?} suppress={:?}\nhud: fields={:?}",
        c.ledger.debt_cap_s,
        c.ledger.accrue_per_work_s.num,
        c.ledger.accrue_per_work_s.den,
        c.ledger.repay_high.num,
        c.ledger.repay_high.den,
        c.ledger.carry_over,
        c.breaks
            .iter()
            .map(|b| format!("{}({})", b.tier.as_str(), super::format_duration(b.duration_ms)))
            .collect::<Vec<_>>()
            .join(", "),
        c.inputs.away,
        c.inputs.suppress,
        c.hud.fields,
    )
}
