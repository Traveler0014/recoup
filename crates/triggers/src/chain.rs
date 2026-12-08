//! 宿主按注册顺序调用。自己处理就停，传给下一个或两者就继续。

use crate::{Effect, Reply, StopAt, Trace, WalkOut};

pub(crate) fn drive(
    ids: &[&'static str],
    mut step: impl FnMut(&'static str, Option<&Effect>) -> Reply,
) -> WalkOut {
    let mut opening = None;
    let mut upstream: Option<Effect> = None;
    let mut trace = Vec::new();
    for &id in ids {
        let reply = step(id, upstream.as_ref());
        trace.push(Trace {
            id,
            kind: reply.kind(),
            carried_opening: reply.carried_opening(),
        });
        match reply {
            Reply::Handle { opening: next, .. } => {
                if opening.is_none() {
                    opening = next;
                }
                return WalkOut {
                    opening,
                    stop: StopAt::Plugin(id),
                    trace,
                };
            }
            Reply::Pass { effect } => {
                upstream = effect;
            }
            Reply::Both {
                opening: next,
                effect,
                ..
            } => {
                if opening.is_none() {
                    opening = next;
                }
                upstream = effect;
            }
        }
    }
    WalkOut {
        opening,
        stop: StopAt::End,
        trace,
    }
}
