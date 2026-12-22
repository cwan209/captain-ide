//! The Captain panel's title. A terminal Captain has no room of its own for its model or spend,
//! so they read here, as in the TUI's sidebar line (T3).

use crate::store::model::{Captain, Data, usd};
use crate::{t, tf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Off,
    /// Working, starting, or with turns queued: the spinner.
    Busy,
    Idle,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Title {
    pub state: State,
    /// `opus · ctx 42% · $1.00 · 评测 24h $0.25`; only the eval spend while Captain is off.
    pub detail: String,
}

impl State {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => t!("未启动", "Not started"),
            Self::Busy => t!("在忙", "Busy"),
            Self::Idle => t!("空闲", "Idle"),
        }
    }
}

/// The spend is what all of Captain's runs cost (its current run's when that is unknown), then the model trials of the last 24 hours (§21.6):
/// the daemon has no "today" total for Captain, so the two are not summed into one.
/// `reports_working` is Claude's own word: a message from its queue starts a turn with the run
/// still `idle`.
#[must_use]
pub fn title(c: Option<&Captain>, reports_working: bool) -> Title {
    let evals = |c: &Captain| {
        c.trial_spent_usd
            .filter(|s| *s > 0.0)
            .map(|s| tf!("评测 24h {}", "evals 24h {}", usd(s, false)))
    };
    let Some(c) = c.filter(|c| !c.mode.is_empty() && c.mode != "off") else {
        // Evals spend whether or not Captain runs (Mac mini 12/21: hidden while it was off).
        return Title {
            state: State::Off,
            detail: c.and_then(evals).unwrap_or_default(),
        };
    };
    let run_state = c.run.as_ref().map_or("", |r| r.state.as_str());
    let busy = matches!(run_state, "working" | "starting") || c.pending_turns > 0;
    let state = if busy || reports_working {
        State::Busy
    } else {
        State::Idle
    };
    let mut parts = Vec::new();
    if let Some(r) = &c.run {
        if !r.model.is_empty() {
            parts.push(r.model.clone());
        }
        if let Some(p) = r.ctx_pct {
            parts.push(format!("ctx {}%", p.round()));
        }
    }
    if let Some((cost, est)) = c.cost() {
        parts.push(usd(cost, est));
    }
    parts.extend(evals(c));
    Title {
        state,
        detail: parts.join(" · "),
    }
}

/// What the panel says where Captain's terminal would be, telling apart a daemon that isn't
/// reachable, a Captain that hasn't started yet (it starts on the first message), one whose last
/// session ended, and one with no terminal (headless).
#[must_use]
pub fn empty_text(d: &Data) -> String {
    if !d.connected {
        return t!(
            "没连上 Captain 后台（captaind）。它起来后这里会自动连上；一直连不上就在终端跑 \
             `capi daemon status` 看看。",
            "Not connected to the Captain daemon (captaind). This connects by itself once it is \
             up; if it never does, run `capi daemon status` in a terminal."
        )
        .to_owned();
    }
    let Some(c) = &d.captain else {
        return t!("正在读 Captain 的状态…", "Reading Captain's status…").to_owned();
    };
    match (c.mode.as_str(), c.run.as_ref()) {
        ("" | "off", None) => t!(
            "Captain 还没开始。在下面说一句话，它就会启动。",
            "Captain hasn't started. Say something below and it will start."
        )
        .to_owned(),
        // Someone stopped it, or took back the message it was starting with: nothing went wrong.
        ("" | "off", Some(r)) if r.state == "killed" => t!(
            "Captain 已停下。在下面说一句话，它就会重新启动。",
            "Captain is stopped. Say something below to start it again."
        )
        .to_owned(),
        ("" | "off", Some(r)) => tf!(
            "Captain 上一次的会话已经结束（{}）。在下面说一句话会重新启动它；\
             一直起不来就看 ~/.captain/logs。",
            "Captain's last session ended ({}). Say something below to start it again; if it \
             never comes up, look in ~/.captain/logs.",
            ended(&r.state)
        ),
        ("headless", _) => t!(
            "Captain 在后台模式运行，没有终端。在下面的输入框跟它说话。",
            "Captain runs in background mode with no terminal. Talk to it in the box below."
        )
        .to_owned(),
        _ => t!(
            "Captain 在运行，正在接上它的终端…",
            "Captain is running; attaching to its terminal…"
        )
        .to_owned(),
    }
}

fn ended(state: &str) -> &str {
    match state {
        "failed" => t!("出错退出", "exited with an error"),
        "exited" | "done" => t!("正常退出", "exited normally"),
        "" => t!("原因不明", "reason unknown"),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::{CaptainRun, Spent};

    #[test]
    fn title_reads_state_model_context_and_spend() {
        assert_eq!(title(None, false).state, State::Off);
        let mut c = Captain {
            mode: "terminal".into(),
            run: Some(CaptainRun {
                state: "idle".into(),
                model: "opus".into(),
                ctx_pct: Some(41.6),
                cost_usd: Some(1.0),
                ..CaptainRun::default()
            }),
            trial_spent_usd: Some(0.25),
            ..Captain::default()
        };
        let t = title(Some(&c), false);
        assert_eq!(
            (t.state, t.detail.as_str()),
            (State::Idle, "opus · ctx 42% · $1.00 · 评测 24h $0.25")
        );
        assert_eq!(title(Some(&c), true).state, State::Busy);
        // A resumed session's run counts only its own spend: all of Captain's runs are shown.
        let mut all = c.clone();
        all.spent = Some(Spent {
            usd: 0.4,
            is_estimate: false,
        });
        assert!(title(Some(&all), false).detail.contains("· $0.40 ·"));
        c.pending_turns = 1;
        c.trial_spent_usd = None;
        if let Some(r) = c.run.as_mut() {
            r.ctx_pct = None;
            r.cost_usd = Some(0.0);
        }
        let t = title(Some(&c), false);
        assert_eq!((t.state, t.detail.as_str()), (State::Busy, "opus"));
        c.mode = "off".into();
        assert_eq!(title(Some(&c), false).state, State::Off);
        c.trial_spent_usd = Some(0.05);
        assert_eq!(title(Some(&c), false).detail, "评测 24h $0.050");
    }

    #[test]
    fn the_empty_panel_says_why_captain_is_not_there() {
        let mut d = Data::default();
        assert!(empty_text(&d).starts_with("没连上 Captain 后台"));
        d.connected = true;
        d.captain = Some(Captain {
            mode: "off".into(),
            ..Captain::default()
        });
        assert_eq!(
            empty_text(&d),
            "Captain 还没开始。在下面说一句话，它就会启动。"
        );
        d.captain = Some(Captain {
            mode: "off".into(),
            run: Some(CaptainRun {
                state: "failed".into(),
                ..CaptainRun::default()
            }),
            ..Captain::default()
        });
        assert!(empty_text(&d).contains("已经结束（出错退出）"));
        if let Some(r) = d.captain.as_mut().and_then(|c| c.run.as_mut()) {
            r.state = "killed".into();
        }
        assert!(empty_text(&d).starts_with("Captain 已停下"));
        d.captain = Some(Captain {
            mode: "headless".into(),
            ..Captain::default()
        });
        assert!(empty_text(&d).contains("没有终端"));
    }
}
