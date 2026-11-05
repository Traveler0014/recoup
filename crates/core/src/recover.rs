//! 启动收尾：把上一次进程没写完的会话与休息补上。
//!
//! 为什么需要它：正常退出会走 `Engine::shutdown`，把进行中的会话与休息写成事件；
//! 但 Ctrl+C、任务管理器结束进程、蓝屏、断电都不会。事件流于是留下一个"开着"的
//! 工作区间——账本按事件边界累计工作时，会把这段空档（可以是几天）整段记成工作。
//! 现场数据里出现过 `unrested_s = 1315 小时`，就是这么来的。
//!
//! 收尾时间用**最后一条事件的时间**，不是 `now`：那之后没有任何证据说明人还在，
//! 用 `now` 反而会把关机的那几天记成工作。事件时间只增不减的契约也不会被破坏。
//!
//! 契约：`close_dangling` 是纯函数（只读事件、只产出事件）；调用方负责落库。

use crate::event::{Confidence, Event, EventKind, Outcome, Tier};

/// 事件流里还开着的会话/休息所占用的 id（调试与测试用）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dangling {
    pub session_id: Option<String>,
    pub break_id: Option<(String, Tier)>,
}

/// 扫描事件流，找出没写完的会话与休息。
pub fn scan(events: &[Event]) -> Dangling {
    let mut d = Dangling::default();
    for ev in events {
        match &ev.kind {
            EventKind::WorkStarted { session_id } => d.session_id = Some(session_id.clone()),
            EventKind::WorkEnded { .. } | EventKind::SessionClosed { .. } => d.session_id = None,
            EventKind::BreakRestStarted { break_id, tier, .. } => {
                d.break_id = Some((break_id.clone(), *tier))
            }
            EventKind::BreakRestEnded { .. }
            | EventKind::BreakSettled { .. }
            | EventKind::BreakSkipped { .. } => d.break_id = None,
            _ => {}
        }
    }
    d
}

/// 产出"把上一次进程留下的烂摊子收尾"的事件。没有烂摊子时返回空 vec。
///
/// 休息按 `Partial` 结算、证据全 0：那些秒数没有任何证据支持，不能白送信用。
pub fn close_dangling(events: &[Event]) -> Vec<Event> {
    let Some(tail) = events.last() else {
        return Vec::new();
    };
    let at = tail.at_ms;
    let d = scan(events);
    let mut out = Vec::new();
    if let Some((break_id, tier)) = d.break_id {
        out.push(Event::new(
            at,
            EventKind::BreakRestEnded {
                break_id: break_id.clone(),
            },
        ));
        out.push(Event::new(
            at,
            EventKind::BreakSettled {
                break_id,
                tier,
                outcome: Outcome::Partial,
                actual_s: 0,
                away_s: 0,
                idle_s: 0,
                confidence: Confidence::Medium,
            },
        ));
    }
    if let Some(session_id) = d.session_id {
        out.push(Event::new(
            at,
            EventKind::WorkEnded {
                session_id: session_id.clone(),
            },
        ));
        out.push(Event::new(
            at,
            EventKind::SessionClosed {
                session_id,
                after_idle_s: 0,
            },
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{VirtualClock, HOUR, MIN};
    use crate::ledger::{reduce, LedgerPolicy};

    const T0: i64 = 1_700_000_000_000;

    #[test]
    fn a_clean_stream_needs_nothing() {
        let ev = vec![
            Event::new(
                T0,
                EventKind::WorkStarted {
                    session_id: "s1".into(),
                },
            ),
            Event::new(
                T0 + 20 * MIN,
                EventKind::SessionClosed {
                    session_id: "s1".into(),
                    after_idle_s: 1800,
                },
            ),
        ];
        assert!(close_dangling(&ev).is_empty());
    }

    #[test]
    fn a_crashed_session_is_closed_at_the_last_event() {
        let ev = vec![Event::new(
            T0,
            EventKind::WorkStarted {
                session_id: "s1".into(),
            },
        )];
        let fixed = close_dangling(&ev);
        let names: Vec<&str> = fixed.iter().map(|e| e.kind.name()).collect();
        assert_eq!(names, vec!["work_ended", "session_closed"]);
        assert_eq!(fixed[0].at_ms, T0, "收尾时间是最后一条事件的时间");

        // 收尾之后，第二天重启不该把那 20 小时算成工作。
        let mut stream = ev;
        stream.extend(fixed);
        stream.push(Event::new(
            T0 + 20 * HOUR,
            EventKind::WorkStarted {
                session_id: "s2".into(),
            },
        ));
        let p = LedgerPolicy::default();
        let bal = reduce(&stream, &p, &VirtualClock::new(T0 + 20 * HOUR + MIN));
        assert!(
            bal.unrested_s <= 60,
            "跨进程的空档不算工作：{}",
            bal.unrested_s
        );
    }

    #[test]
    fn a_crashed_break_settles_with_零_credit() {
        let ev = vec![
            Event::new(
                T0,
                EventKind::WorkStarted {
                    session_id: "s1".into(),
                },
            ),
            Event::new(
                T0 + 30 * MIN,
                EventKind::BreakRestStarted {
                    break_id: "short-brk-2".into(),
                    tier: Tier::Short,
                    planned_s: 90,
                    min_s: 40,
                },
            ),
        ];
        let fixed = close_dangling(&ev);
        let names: Vec<&str> = fixed.iter().map(|e| e.kind.name()).collect();
        assert_eq!(
            names,
            vec![
                "break_rest_ended",
                "break_settled",
                "work_ended",
                "session_closed"
            ]
        );
        match &fixed[1].kind {
            EventKind::BreakSettled {
                outcome, actual_s, ..
            } => {
                assert_eq!(*outcome, Outcome::Partial);
                assert_eq!(*actual_s, 0, "没有证据的秒数不能当休息");
            }
            other => panic!("{other:?}"),
        }
    }
}
