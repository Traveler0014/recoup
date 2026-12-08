//! 五个插件。过线且本家冷却已过就自己处理并带上开口，然后停；否则传给下一个。
//!
//! `whisper` / `settle` 只标在开口上。遍历不读种类，全屏、离开、表面开着也不改这句。
//! 接受仍按插件标识做功。在座、离开、锁屏、熄屏、全屏、表面开着时改不改返回，留到以后。

use recoup_core::Channel;

use crate::{
    CompleteCtx, EaseItem, Kind, OnFullscreen, Reply, Request, TickCtx, CRAMP, FILM, POSTURE,
    STUCK, WATER,
};

const FILM_TEXT: &str = "视网膜快烧屏了，移开视线眨一分钟刷新";
const CRAMP_NEAR: &str = "对焦环卡死在近处了，看远处几分钟拧松上点润滑";
const CRAMP_WITH_SILT: &str = "对焦环卡死了，人也坐坨了，离座晃两分钟，看远把两样一块儿松开。";
const POSTURE_TEXT: &str = "人像外卖面一样坐坨了，坐着闭眼拌不开，起来走两步抖散";
const STUCK_TEXT: &str = "脑子后台挂满了，离开屏幕划掉几个";
const FRESH_TEXT: &str = "壶里白水见底了，续一口，或者续一杯";
const TEA_TEXT: &str = "泡好的茶攒够一壶了，一次倒掉";

pub(crate) fn on_tick(id: &str, ctx: &TickCtx<'_>) -> Reply {
    match id {
        FILM => film(ctx),
        CRAMP => cramp(ctx),
        POSTURE => posture(ctx),
        STUCK => stuck(ctx),
        WATER => water(ctx),
        _ => Reply::Pass { effect: None },
    }
}

pub(crate) fn on_complete(id: &str, ctx: &CompleteCtx<'_>) -> Reply {
    let _ = (id, ctx.upstream);
    Reply::Handle {
        opening: None,
        done: vec![EaseItem {
            channel: Channel::Silt,
            amount: ctx.lines.complete_ease,
        }],
        effect: None,
    }
}

fn film(ctx: &TickCtx<'_>) -> Reply {
    speak(
        FILM,
        high(ctx.body.film, ctx.lines.film_line, ctx.rates.film_cap),
        ctx.lines.film_cooldown_ms,
        ctx,
        Kind::Whisper,
        OnFullscreen::Allow,
        FILM_TEXT,
    )
}

fn cramp(ctx: &TickCtx<'_>) -> Reply {
    let text = if ctx.body.silt >= ctx.lines.silt_line {
        CRAMP_WITH_SILT
    } else {
        CRAMP_NEAR
    };
    speak(
        CRAMP,
        high(ctx.body.cramp, ctx.lines.cramp_line, ctx.rates.cramp_cap),
        ctx.lines.cramp_cooldown_ms,
        ctx,
        Kind::Settle,
        OnFullscreen::Hold,
        text,
    )
}

fn posture(ctx: &TickCtx<'_>) -> Reply {
    speak(
        POSTURE,
        high(ctx.body.silt, ctx.lines.silt_line, ctx.rates.silt_cap),
        ctx.lines.silt_cooldown_ms,
        ctx,
        Kind::Whisper,
        OnFullscreen::Allow,
        POSTURE_TEXT,
    )
}

fn stuck(ctx: &TickCtx<'_>) -> Reply {
    speak(
        STUCK,
        high(ctx.body.stuck, ctx.lines.stuck_line, ctx.rates.stuck_cap),
        ctx.lines.stuck_cooldown_ms,
        ctx,
        Kind::Settle,
        OnFullscreen::Hold,
        STUCK_TEXT,
    )
}

fn water(ctx: &TickCtx<'_>) -> Reply {
    let tea = high(ctx.body.prepee, ctx.lines.prepee_line, ctx.rates.prepee_cap);
    let fresh = if ctx.body.fresh < ctx.lines.fresh_line && ctx.lines.fresh_line > 0 {
        ((ctx.lines.fresh_line - ctx.body.fresh) as i128 * 1_000_000 / ctx.lines.fresh_line as i128)
            as i64
    } else {
        0
    };
    let text = match (fresh > 0, tea > 0) {
        (true, true) => format!("{FRESH_TEXT}{TEA_TEXT}"),
        (true, false) => FRESH_TEXT.to_string(),
        (false, true) => TEA_TEXT.to_string(),
        (false, false) => String::new(),
    };
    speak(
        WATER,
        fresh.max(tea),
        ctx.lines.water_cooldown_ms,
        ctx,
        Kind::Whisper,
        OnFullscreen::Allow,
        &text,
    )
}

fn speak(
    id: &'static str,
    urgency: i64,
    cooldown_ms: i64,
    ctx: &TickCtx<'_>,
    kind: Kind,
    fullscreen: OnFullscreen,
    text: &str,
) -> Reply {
    if urgency <= 0 || cooling(id, ctx.now_ms, cooldown_ms, ctx.prompts) {
        return Reply::Pass { effect: None };
    }
    Reply::Handle {
        opening: Some(Request {
            id,
            urgency,
            kind,
            text: text.to_string(),
            fullscreen,
        }),
        done: Vec::new(),
        effect: None,
    }
}

fn cooling(id: &str, now: i64, cooldown_ms: i64, prompts: &[crate::PromptRecord]) -> bool {
    prompts
        .iter()
        .rev()
        .find(|p| p.trigger == id)
        .is_some_and(|p| now.saturating_sub(p.at_ms) < cooldown_ms)
}

fn high(value: i64, line: i64, cap: i64) -> i64 {
    if value <= line || cap <= line {
        0
    } else {
        ((value - line) as i128 * 1_000_000 / (cap - line) as i128) as i64
    }
}
