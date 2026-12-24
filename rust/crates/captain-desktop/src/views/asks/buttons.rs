//! The buttons of a card and what each one calls. Nothing here talks to the daemon.

use serde_json::json;

use super::card::{
    Act, Button, Kind, OUTSIDE_SANDBOX, STOPPED, Send, TextKind, accepts, leader_for, send,
};
use super::choices::Asked;
use super::daemon_text::{self, Next, Said};
use super::{verdict, wording};
use crate::store::model::{Ask, Data, Node};
use crate::views::Call;
use crate::{t, tf};

fn allow_button(label: &'static str, params: serde_json::Value) -> Button {
    button(label, Act::Call(send(label, "ask.decide", params)))
}

fn button(label: impl Into<String>, act: Act) -> Button {
    Button {
        label: label.into(),
        act,
    }
}

/// Allow or deny a command. "Once" only stands beside the wider allow: alone it adds nothing.
fn permission_buttons(d: &Data, a: &Ask, node: Option<&Node>) -> Vec<Button> {
    let for_task = a.task_id.is_some()
        && [OUTSIDE_SANDBOX, STOPPED]
            .iter()
            .any(|m| a.body.starts_with(m));
    let mut out = vec![
        allow_button(
            if for_task {
                t!("允许这一次", "Allow once")
            } else {
                t!("允许", "Allow")
            },
            json!({"id": a.id, "decision": "allow"}),
        ),
        button(t!("拒绝…", "Deny…"), Act::Text(TextKind::Deny)),
    ];
    if for_task {
        out.insert(
            1,
            allow_button(
                t!("这个任务里都允许", "Allow for this task"),
                json!({"id": a.id, "decision": "allow", "scope": "task"}),
            ),
        );
    }
    if let Some(leader) = node.and_then(|n| leader_for(d, n)) {
        out.push(button(
            t!("转给负责人", "Pass to leader"),
            Act::Call(send(
                t!("转给负责人", "Pass to leader"),
                "ask.route",
                json!({"id": a.id, "routeTo": format!("leader:{leader}")}),
            )),
        ));
    }
    out
}

pub(super) fn buttons(
    d: &Data,
    a: &Ask,
    kind: Kind,
    node: Option<&Node>,
    asked: Option<&Asked>,
) -> Vec<Button> {
    let options = option_buttons(a, asked);
    let dismiss = |label| {
        button(
            label,
            Act::Call(send(label, "ask.dismiss", json!({"id": a.id}))),
        )
    };
    // Beside offered answers, "Answer" read as one more of them (Mac mini 12/22).
    let own = if kind == Kind::VerifyFail {
        t!("说要怎么改…", "Say what to change…")
    } else if options.is_empty() {
        t!("回答", "Answer")
    } else {
        t!("自己写…", "Write your own…")
    };
    let answer = button(own, Act::Text(TextKind::Answer));

    let reverify = node.map(|n| {
        button(
            t!("重新验收", "Verify again"),
            Act::Call(send(
                tf!("重新验收「{}」", "Verify “{}” again", n.title),
                "task.verify",
                json!({"id": n.id}),
            )),
        )
    });
    match kind {
        Kind::Permission => permission_buttons(d, a, node),
        Kind::TerminalPermission | Kind::TerminalQuestion => match (&a.run_id, &a.task_id) {
            (Some(run), Some(task)) => vec![button(
                t!("去终端回答", "Answer in terminal"),
                Act::TakeOver {
                    run: run.clone(),
                    task: task.clone(),
                },
            )],
            _ => Vec::new(),
        },
        Kind::PlanReview => a
            .task_id
            .iter()
            .map(|t| button(t!("去计划页", "Open plan"), Act::OpenPlan(t.clone())))
            .collect(),
        Kind::PickVersion => a
            .task_id
            .iter()
            .map(|t| button(t!("去选", "Pick one"), Act::OpenEval(t.clone())))
            .collect(),
        Kind::VerifyFail => failed_buttons(a, answer, reverify, dismiss(t!("不处理", "Dismiss"))),
        Kind::Void => reverify
            .into_iter()
            .chain([answer, dismiss(t!("不处理", "Dismiss"))])
            .collect(),
        Kind::Interrupted => node
            .map(|n| {
                let open = t!("打开任务", "Open task");
                button(open, Act::OpenTask(n.id.clone()))
            })
            .into_iter()
            .chain([
                dismiss(t!("知道了", "Got it")),
                button(
                    t!("给它留话", "Leave it a note"),
                    Act::Text(TextKind::Answer),
                ),
            ])
            .collect(),
        Kind::Note => vec![dismiss(t!("知道了", "Got it"))],
        Kind::Blocked | Kind::Handover => {
            handover_buttons(a, node, dismiss(t!("不处理", "Dismiss")))
        }
        Kind::Question => options
            .into_iter()
            .chain([answer, dismiss(t!("不处理", "Dismiss"))])
            .collect(),
    }
}

/// What the person can do about one of the daemon's own cards. A call that settles the matter
/// closes the card with it.
pub(super) fn said_buttons(d: &Data, a: &Ask, said: &Said, node: Option<&Node>) -> Vec<Button> {
    let close = Call::new("ask.dismiss", json!({"id": a.id}));
    let closing = |label: &'static str| {
        let call = send(label, "ask.dismiss", close.params.clone());
        button(label, Act::Call(call))
    };
    let dismiss = closing(t!("不处理", "Dismiss"));
    let open = node.map(|n| button(t!("打开任务", "Open task"), Act::OpenTask(n.id.clone())));
    let copy = daemon_text::command(&said.text)
        .map(|c| button(t!("复制命令", "Copy command"), Act::Copy(c.to_owned())));
    let paid = |label: &'static str, method, params| {
        button(
            label,
            Act::Call(Send {
                after: Some(close.clone()),
                ..send(label, method, params)
            }),
        )
    };
    let next = offered(a, said.next);
    let mut out: Vec<Button> = match next {
        Next::Choose => option_buttons(a, None)
            .into_iter()
            .chain([button(
                t!("自己写…", "Write your own…"),
                Act::Text(TextKind::Answer),
            )])
            .chain([dismiss])
            .collect(),
        Next::Decide => buttons(d, a, Kind::Permission, node, None),
        Next::Terminal => buttons(d, a, Kind::TerminalPermission, node, None),
        Next::YesNo => vec![
            answer_with(a, t!("允许", "Allow"), "yes"),
            answer_with(a, t!("不允许", "Don't allow"), "no"),
        ],
        Next::GoOn => [go_on(a)].into_iter().chain(open).collect(),
        Next::Read => vec![closing(t!("知道了", "Got it"))],
        Next::SendAgain => daemon_text::to_send_again(&a.body)
            .map(|m| button(t!("复制消息", "Copy messages"), Act::Copy(m)))
            .into_iter()
            .chain([dismiss])
            .collect(),
        Next::Connectors => vec![
            button(t!("去连接器页", "Open connectors"), Act::OpenConnectors),
            dismiss,
        ],
        Next::Resume => [answer_with(a, t!("接着做", "Go on"), daemon_text::GO_ON)]
            .into_iter()
            .chain(open)
            .chain([dismiss])
            .collect(),
        Next::Start { leader } => {
            let leads = a.run_id.as_ref().and_then(|r| d.runs.get(r));
            let leader = leader || leads.is_some_and(|r| r.role == "leader");
            let start = node.map(|n| {
                let params = if leader {
                    json!({"taskId": n.id, "role": "leader"})
                } else {
                    json!({"taskId": n.id})
                };
                paid(t!("重试", "Try again"), "run.start", params)
            });
            in_order(start, copy, open, dismiss)
        }
        // First to say what is missing: checking the same work again costs a check.
        Next::Verify => a
            .run_id
            .iter()
            .map(|_| {
                button(
                    t!("给它留话", "Leave it a note"),
                    Act::Text(TextKind::Answer),
                )
            })
            .chain(node.map(|n| {
                let params = json!({"id": n.id});
                paid(t!("重新验收", "Verify again"), "task.verify", params)
            }))
            .chain(open)
            .chain([dismiss])
            .collect(),
        Next::Deliver => {
            let again = answer_with(a, t!("再试一次", "Try again"), daemon_text::RETRY);
            in_order(Some(again), copy, open, dismiss)
        }
        Next::Offer => {
            let (label, words) = daemon_text::deliver(&a.options);
            let deliver = answer_with(a, label, words);
            [deliver].into_iter().chain(open).chain([dismiss]).collect()
        }
        // It only opens the page: one press must not start work nobody has read.
        Next::OpenPlan => node
            .map(|n| {
                let root = d.root_of(&n.id).to_owned();
                button(t!("去计划页", "Open plan"), Act::OpenPlan(root))
            })
            .into_iter()
            .chain([dismiss])
            .collect(),
        Next::OpenTask => open_buttons(a, open, copy, dismiss),
    };
    add_tell_captain(&mut out, a, next);
    out
}

fn in_order(
    first: Option<Button>,
    copy: Option<Button>,
    open: Option<Button>,
    dismiss: Button,
) -> Vec<Button> {
    let shown = [first, copy, open, Some(dismiss)];
    shown.into_iter().flatten().collect()
}

/// A card from before it offered to let the agent go on starts a new one.
fn offered(a: &Ask, next: Next) -> Next {
    if next == Next::Resume && !a.options.iter().any(|o| o == daemon_text::GO_ON) {
        return Next::Start { leader: false };
    }
    next
}

/// Work that needs a word more than a button: before the last button, which closes the card.
fn add_tell_captain(out: &mut Vec<Button>, a: &Ask, next: Next) {
    let work = [
        Next::Start { leader: false },
        Next::Start { leader: true },
        Next::Resume,
        Next::Verify,
        Next::Deliver,
        Next::Offer,
        Next::OpenTask,
    ];
    if work.contains(&next) && captain_hears(a) {
        let tell = button(
            t!("告诉 Quoll…", "Tell Quoll…"),
            Act::Text(TextKind::Answer),
        );
        out.insert(out.len().saturating_sub(1), tell);
    }
}

/// Words typed on such a card go to Captain: no agent is behind it (the daemon's
/// `heard_by_nobody`).
fn captain_hears(a: &Ask) -> bool {
    a.run_id.is_none() && matches!(a.kind.as_str(), "event" | "stuck")
}

/// Captain waits for this card to be closed.
fn go_on(a: &Ask) -> Button {
    let label = t!("继续启动", "Go on");
    let close = send(label, "ask.dismiss", json!({"id": a.id}));
    button(label, Act::Call(close))
}

fn open_buttons(
    a: &Ask,
    open: Option<Button>,
    copy: Option<Button>,
    dismiss: Button,
) -> Vec<Button> {
    // Only an ask about a run has someone to read an answer.
    let label = if a.kind == "question" {
        t!("回答", "Answer")
    } else {
        t!("给它留话", "Leave it a note")
    };
    let answer = a
        .run_id
        .as_ref()
        .map(|_| button(label, Act::Text(TextKind::Answer)));
    let (first, second) = if a.kind == "question" {
        (answer, open)
    } else {
        (open, answer)
    };
    first
        .into_iter()
        .chain(second)
        .chain(copy)
        .chain([dismiss])
        .collect()
}

/// A failed check: take it as it is, say what to change, or check again.
fn failed_buttons(
    a: &Ask,
    answer: Button,
    reverify: Option<Button>,
    dismiss: Button,
) -> Vec<Button> {
    // First, and filled: the card says what the checks found, not what came out of the work, and
    // asked to accept it unseen (real Claude, 12/23).
    let look = a.task_id.clone().filter(|_| accepts(a));
    let accept =
        accepts(a).then(|| answer_with(a, t!("就这样接受", "Accept as is"), verdict::ACCEPT));
    look.map(|t| button(t!("看成果", "See the result"), Act::OpenResult(t)))
        .into_iter()
        .chain(accept)
        .chain([answer])
        .chain(reverify)
        .chain([dismiss])
        .collect()
}

/// A button that answers the ask with `text`, as if typed.
fn answer_with(a: &Ask, label: impl Into<String>, text: &str) -> Button {
    let label = label.into();
    button(
        label.clone(),
        Act::Call(send(
            tf!("回答「{}」", "Answer “{}”", label),
            "ask.answer",
            json!({"id": a.id, "text": text}),
        )),
    )
}

/// The answers the asker offered, or else those in its text: a press answers with that text, as if
/// typed. Offered as bare letters, they say what the text has for them.
fn option_buttons(a: &Ask, asked: Option<&Asked>) -> Vec<Button> {
    let written = asked.map_or(&[][..], |q| &q.choices);
    if a.options.is_empty() {
        let answer = |(sign, text): &(char, String)| {
            answer_with(a, format!("{sign}. {text}"), &format!("({sign}) {text}"))
        };
        return written.iter().map(answer).collect();
    }
    let bare = |o: &String, sign: char| o.trim_matches(['(', ')', '.']) == sign.to_string();
    a.options
        .iter()
        .take(4)
        .map(|o| match written.iter().find(|(sign, _)| bare(o, *sign)) {
            Some((sign, text)) => answer_with(a, format!("{sign}. {text}"), o),
            None if a.goes_on_with.as_ref() == Some(o) => {
                let label = tf!("{}（先按这个做了）", "{} (going on with this)", o);
                answer_with(a, label, o)
            }
            None => answer_with(a, o.clone(), o),
        })
        .collect()
}

/// A worker that stopped without handing over: hand the task to the verifier, answer the worker,
/// or stop it. Handing over or stopping says all the ask asked, so the ask closes then.
fn handover_buttons(a: &Ask, node: Option<&Node>, dismiss: Button) -> Vec<Button> {
    let verify = node.map(|n| {
        button(
            t!("交给验收", "Hand to verify"),
            Act::Call(Send {
                after: Some(Call::new("ask.dismiss", json!({"id": a.id}))),
                ..send(
                    tf!("「{}」交给验收", "Hand “{}” to verify", n.title),
                    // Not a status change: one made by a person starts no check.
                    "task.verify",
                    json!({"id": n.id}),
                )
            }),
        )
    });
    let stop = a.run_id.as_ref().map(|r| {
        button(
            t!("停止", "Stop"),
            Act::Call(Send {
                // The press is the person's confirmation, as with the task menu's
                // stop: the daemon refuses an unconfirmed run.stop (#648).
                label: t!("停止 agent", "Stop agent").into(),
                call: Call::new("run.stop", json!({"id": r})).confirmed(),
                after: Some(Call::new("ask.dismiss", json!({"id": a.id}))),
            }),
        )
    });
    let mut first: Vec<Button> = verify
        .into_iter()
        .chain([button(t!("回复它", "Reply"), Act::Text(TextKind::Answer))])
        .collect();
    // It says itself that the work is not done: a check would only find the same.
    if wording::is_blocked(a) {
        first.reverse();
    }
    first.into_iter().chain(stop).chain([dismiss]).collect()
}
