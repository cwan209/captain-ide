//! The Captain panel's title. A terminal Captain has no room of its own for its model or spend,
//! so they read here, as in the TUI's sidebar line (T3).

use crate::store::model::{Captain, Data, usd};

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
    /// `opus · ctx 42% · $1.00 · 试验 24h $0.25`; empty while Captain is off.
    pub detail: String,
}

impl State {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "未启动",
            Self::Busy => "在忙",
            Self::Idle => "空闲",
        }
    }
}

/// The spend is what all of Captain's runs cost (its current run's when that is unknown), then the model trials of the last 24 hours (§21.6):
/// the daemon has no "today" total for Captain, so the two are not summed into one.
#[must_use]
pub fn title(c: Option<&Captain>) -> Title {
    let Some(c) = c.filter(|c| !c.mode.is_empty() && c.mode != "off") else {
        return Title {
            state: State::Off,
            detail: String::new(),
        };
    };
    let run_state = c.run.as_ref().map_or("", |r| r.state.as_str());
    let state = if matches!(run_state, "working" | "starting") || c.pending_turns > 0 {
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
    if let Some(trials) = c.trial_spent_usd.filter(|s| *s > 0.0) {
        parts.push(format!("试验 24h {}", usd(trials, false)));
    }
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
        return "没连上 Captain 后台（captaind）。它起来后这里会自动连上；一直连不上就在终端跑 \
                `capi daemon status` 看看。"
            .to_owned();
    }
    let Some(c) = &d.captain else {
        return "正在读 Captain 的状态…".to_owned();
    };
    match (c.mode.as_str(), c.run.as_ref()) {
        ("" | "off", None) => "Captain 还没开始。在下面说一句话，它就会启动。".to_owned(),
        ("" | "off", Some(r)) => format!(
            "Captain 上一次的会话已经结束（{}）。在下面说一句话会重新启动它；\
             一直起不来就看 ~/.captain/logs。",
            ended(&r.state)
        ),
        ("headless", _) => "Captain 在后台模式运行，没有终端。在下面的输入框跟它说话。".to_owned(),
        _ => "Captain 在运行，正在接上它的终端…".to_owned(),
    }
}

fn ended(state: &str) -> &str {
    match state {
        "failed" => "出错退出",
        "killed" => "被停掉了",
        "exited" | "done" => "正常退出",
        "" => "原因不明",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::{CaptainRun, Spent};

    #[test]
    fn title_reads_state_model_context_and_spend() {
        assert_eq!(title(None).state, State::Off);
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
        let t = title(Some(&c));
        assert_eq!(
            (t.state, t.detail.as_str()),
            (State::Idle, "opus · ctx 42% · $1.00 · 试验 24h $0.25")
        );
        // A resumed session's run counts only its own spend: all of Captain's runs are shown.
        let mut all = c.clone();
        all.spent = Some(Spent {
            usd: 0.4,
            is_estimate: false,
        });
        assert!(title(Some(&all)).detail.contains("· $0.40 ·"));
        c.pending_turns = 1;
        c.trial_spent_usd = None;
        if let Some(r) = c.run.as_mut() {
            r.ctx_pct = None;
            r.cost_usd = Some(0.0);
        }
        let t = title(Some(&c));
        assert_eq!((t.state, t.detail.as_str()), (State::Busy, "opus"));
        c.mode = "off".into();
        assert_eq!(title(Some(&c)).state, State::Off);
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
        d.captain = Some(Captain {
            mode: "headless".into(),
            ..Captain::default()
        });
        assert!(empty_text(&d).contains("没有终端"));
    }
}
