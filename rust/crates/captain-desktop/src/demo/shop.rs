//! A plan of three layers for the demo window and the tests of the plan page: three parts with
//! three tasks each, waits across the parts, an opening with drawings and two decisions.

use std::fmt::Write as _;

use captain_protocol::CaptainError;
use serde_json::{Value, json};

use super::plan::{AT, ROOT, known, node, review, section, thread};
use crate::store::Store;

/// `(id ending, parent's, title, brief, acceptance, wave)`, in the order of the plan.
type Task = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    Option<u32>,
);

const TASKS: [Task; 12] = [
    (
        "10",
        "",
        "结账时先留住书",
        "放进结账的书，别人不能再买走。",
        "两个人不能同时买走最后一本。",
        None,
    ),
    (
        "11",
        "10",
        "加一张留书表",
        "记下哪本书留给了谁、留到几点。",
        "旧订单不受影响。",
        Some(0),
    ),
    (
        "12",
        "10",
        "打开结账就留书",
        "顾客付款的时候，这本书不再卖给别人。",
        "两个人不能同时结账最后一本。",
        Some(1),
    ),
    (
        "13",
        "10",
        "到时间就放回",
        "超过时间没付款，书重新上架。",
        "一分钟内回到可以卖的状态。",
        Some(2),
    ),
    (
        "20",
        "",
        "付款放到后台",
        "顾客不用等银行，马上看到订单。",
        "高峰时 0.3 秒内看到订单。",
        None,
    ),
    (
        "21",
        "20",
        "付款先排队",
        "订单先存下来，付款排队去做。",
        "银行很慢时，订单也不会丢。",
        Some(0),
    ),
    (
        "22",
        "20",
        "失败的付款再试",
        "银行没有回答时，隔一会儿再试，最多五次。",
        "同一笔钱不会扣两次。",
        Some(1),
    ),
    (
        "23",
        "20",
        "付款失败发邮件",
        "五次都不行，就发邮件请顾客重新付款。",
        "邮件里的链接能直接付款。",
        Some(3),
    ),
    (
        "30",
        "",
        "用大促的流量验证",
        "先看到数字，再给顾客用。",
        "报告里有改之前和改之后的数字。",
        None,
    ),
    (
        "31",
        "30",
        "重放去年的高峰",
        "把去年大促一小时的访问再放一遍。",
        "访问量和去年差不到百分之五。",
        Some(0),
    ),
    (
        "32",
        "30",
        "比较前后的数字",
        "同样的访问，旧的跑一次，新的跑一次。",
        "两次的数字放在一张表里。",
        Some(2),
    ),
    (
        "33",
        "30",
        "先给一成顾客用",
        "只对一成顾客打开，看一天。",
        "可以一键关掉。",
        Some(3),
    ),
];

/// What a leader makes of task 2.2 when it is asked to break it down: a level more.
const DEEPER: [Task; 2] = [
    (
        "24",
        "22",
        "隔一会儿再问银行",
        "银行没有回答时，过一会儿再问一次。",
        "五次以后不再问。",
        Some(1),
    ),
    (
        "25",
        "22",
        "认出已扣的款",
        "再试之前先看这笔钱扣过没有。",
        "同一笔钱不会扣两次。",
        Some(1),
    ),
];

/// The first has to finish before the second.
const WAITS: [(&str, &str); 7] = [
    ("11", "12"),
    ("12", "13"),
    ("21", "22"),
    ("13", "23"),
    ("22", "23"),
    ("12", "32"),
    ("32", "33"),
];

/// The id of a task by its ending.
#[must_use]
pub fn id(end: &str) -> String {
    if end.is_empty() {
        return ROOT.into();
    }
    format!("t_{end:0>32}")
}

fn parts() -> Value {
    json!({
        "goal": "大促时结账不再卡住，一本书也不会卖给两个人。",
        "facts": ["3 部分，9 个任务", "每部分一个 PR"],
        "opening": {
            "problem": "顾客点「购买」以后，页面要等银行回答。平时不到一秒，去年大促时要 4 到 6 秒，五个人里有一个没等到就走了。等的时候书也没有留住，有 212 次同一本书卖给了两个人，每次都要退款道歉。",
            "today": {
                "text": "页面一直等到银行回答，才告诉顾客订单成了。",
                "drawing": "flowchart LR\n  buy[点购买] --> stock[看有没有货] --> bank[等银行回答] --> done[显示订单]\n  bank -->|这时候| other[别人也买走同一本]",
            },
            "after": {
                "text": "先留住书、存好订单，顾客马上看到结果；付款在后台做。",
                "drawing": "flowchart LR\n  buy[点购买] --> hold[留住这本书]:::part1 --> save[存好订单]:::part2 --> done[显示订单]\n  save --> pay[后台付款]:::part2 -->|失败| mail[发邮件]:::part2",
            },
            "approach": "第 1 部分先把书留住，这样晚一点收钱也安全。第 2 部分把等银行这一步拿到后台。这两部分可以同时做。第 3 部分用去年的流量证明有用，再给顾客用。",
            "leftOut": ["换一家支付公司", "搜索的速度"],
        },
        "decisions": [
            {
                "question": "书留多久？", "task": id("12"),
                "background": "太短，顾客还没付完书就没了；太长，别人想买买不到。",
                "choice": "10 分钟", "why": "去年 97% 的付款在 10 分钟内完成。",
                "details": {"pros": "几乎所有人都够用", "cons": "很慢的人要重新来", "effort": "小"},
                "alternatives": [
                    {"choice": "到付款结束", "pros": "没有人会丢", "cons": "走开的人一直占着书", "effort": "小"},
                    {"choice": "30 分钟", "pros": "99.6% 的人够用", "cons": "热门书看起来卖完了", "effort": "小"},
                ],
            },
            {
                "question": "排队的付款存在哪里？", "task": id("21"),
                "background": "付款要排队，队伍得存在一个不会丢的地方。",
                "choice": "现在的数据库", "why": "不用多管一个系统，这个量它够用。",
                "details": {"pros": "和订单一起存，不会对不上", "cons": "量再大十倍要换", "effort": "小"},
                "alternatives": [
                    {"choice": "云上的队列", "pros": "量再大也够", "cons": "多一个系统要管", "effort": "中"},
                ],
            },
        ],
        "risks": [{
            "what": "放书的程序停了", "consequence": "书一直留着，别人买不到。",
            "guard": "停了五分钟就报警。",
        }],
    })
}

/// The text that core makes of these parts (`captain-core` `plans/parts.rs`).
fn prose() -> String {
    let p = parts();
    let s = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let list = |v: &Value| {
        let all = v.as_array().into_iter().flatten().map(s);
        all.collect::<Vec<_>>().join(" · ")
    };
    let mut o = format!("{}\n\n{}\n", s(&p["goal"]), list(&p["facts"]));
    let open = &p["opening"];
    let _ = write!(o, "\nProblem: {}\n", s(&open["problem"]));
    for (label, key) in [("Today", "today"), ("After", "after")] {
        let (text, drawing) = (s(&open[key]["text"]), s(&open[key]["drawing"]));
        let _ = write!(o, "\n{label}: {text}\n\n```mermaid\n{drawing}\n```\n");
    }
    let _ = write!(o, "\nApproach: {}\n", s(&open["approach"]));
    let _ = write!(
        o,
        "\nLeft out: {}\n\n### Decisions\n",
        list(&open["leftOut"])
    );
    let details = |o: &mut String, d: &Value| {
        for (label, key) in [("For", "pros"), ("Against", "cons"), ("Effort", "effort")] {
            let _ = write!(o, "\n{label}: {}\n", s(&d[key]));
        }
    };
    for d in p["decisions"].as_array().into_iter().flatten() {
        let _ = write!(o, "\nTo decide: {}\n", s(&d["question"]));
        let _ = write!(o, "\nBackground: {}\n", s(&d["background"]));
        let _ = write!(o, "\n**{}**\n\n{}\n", s(&d["choice"]), s(&d["why"]));
        details(&mut o, &d["details"]);
        for a in d["alternatives"].as_array().into_iter().flatten() {
            let _ = write!(o, "\nAlternative: {}\n", s(&a["choice"]));
            details(&mut o, a);
        }
    }
    o.push_str("\n### Risks\n");
    for r in p["risks"].as_array().into_iter().flatten() {
        let (what, then) = (s(&r["what"]), s(&r["consequence"]));
        let _ = write!(o, "\n**{what}**\n\n{then}\n\n{}\n", s(&r["guard"]));
    }
    o
}

fn nodes(deeper: &[Task]) -> Vec<Value> {
    let mut root = node(ROOT, None, "大促时的结账");
    root["childCount"] = json!(3);
    let all: Vec<&Task> = TASKS.iter().chain(deeper).collect();
    let tasks = all.iter().enumerate();
    let rest = tasks.map(|(i, (end, up, title, brief, acceptance, wave))| {
        let mut n = node(&id(end), Some(&id(up)), title);
        n["ord"] = json!(i);
        n["brief"] = json!(brief);
        n["acceptance"] = json!(acceptance);
        n["wave"] = json!(wave);
        n["childCount"] = json!(all.iter().filter(|t| t.1 == *end).count());
        n
    });
    std::iter::once(root).chain(rest).collect()
}

fn doc() -> Value {
    let prose = prose();
    json!({
        "plan": {"rootTaskId": ROOT, "prose": prose, "version": 1, "approvedAt": null,
                 "approvedBy": null, "parts": parts()},
        "markdown": format!("# 大促时的结账\n\n## Plan\n\n{prose}"),
        "sections": [section(ROOT, "title", 0, 2), section(ROOT, "plan_prose", 4, 0)],
    })
}

fn threads() -> [Value; 3] {
    let says = [("user", "付款的时候关掉页面会怎样？")];
    let whole = [
        ("user", "能赶在大促前一周做完吗？"),
        (
            "captain",
            "能。第 1 和第 2 部分同时做，3.3 可以在 1 月 5 日开始。",
        ),
    ];
    [
        thread(1, &id("12"), "node", "", &says),
        thread(2, &id("32"), "node", "", &[("user", "两次要跑一样久吗？")]),
        thread(3, ROOT, "node", "", &whole),
    ]
}

/// A fake store that answers the plan page's reads with this plan.
#[must_use]
pub fn store() -> Store {
    store_with(&[])
}

/// The same plan with a group inside its second part.
#[must_use]
pub fn deeper_store() -> Store {
    store_with(&DEEPER)
}

fn store_with(deeper: &'static [Task]) -> Store {
    let mut s = Store::fake(known(nodes(deeper), &deps()));
    let threads = threads();
    s.answer_with(move |method, _| Ok::<_, CaptainError>(answer(method, &threads, deeper)));
    s
}

fn deps() -> Value {
    json!(WAITS.map(|(a, b)| json!({"blockerId": id(a), "blockedId": id(b)})))
}

fn answer(method: &str, threads: &[Value], deeper: &[Task]) -> Value {
    match method {
        "task.tree" => json!({
            "nodes": nodes(deeper),
            "deps": deps(),
        }),
        "plan.get" => doc(),
        "comment.list" => json!({"threads": threads}),
        "ask.list" => json!({"items": [review()], "nextCursor": null}),
        "run.list" => json!({"items": [], "nextCursor": null}),
        "system.status" => json!({
            "protocol": "1.28.0", "buildHash": "demo", "daemonEpoch": 1, "phase": "ready",
            "pid": 1, "startedAt": AT, "liveRuns": 0, "defaultModel": "sonnet",
        }),
        _ => json!({}),
    }
}

#[cfg(test)]
mod tests {
    use captain_protocol::Api;

    use super::*;

    #[test]
    fn every_answer_passes_the_snapshot() {
        let api = Api::get().unwrap_or_else(|e| unreachable!("{e}"));
        for m in [
            "task.tree",
            "plan.get",
            "comment.list",
            "ask.list",
            "run.list",
        ] {
            for deeper in [&[][..], &DEEPER] {
                api.check_result(m, &answer(m, &threads(), deeper))
                    .unwrap_or_else(|e| unreachable!("{m}: {e}"));
            }
        }
    }
}
