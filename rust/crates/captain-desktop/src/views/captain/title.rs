//! The Captain panel's title. A terminal Captain has no room of its own for its model or spend,
//! so they read here, as in the TUI's sidebar line (T3).

use crate::store::model::{Captain, usd};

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

/// The spend is what Captain's current run cost, then the model trials of the last 24 hours (§21.6):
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
        if let Some(cost) = r.cost_usd.filter(|c| *c > 0.0) {
            parts.push(usd(cost, r.cost_is_estimate));
        }
    }
    if let Some(trials) = c.trial_spent_usd.filter(|s| *s > 0.0) {
        parts.push(format!("试验 24h {}", usd(trials, false)));
    }
    Title {
        state,
        detail: parts.join(" · "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::CaptainRun;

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
}
