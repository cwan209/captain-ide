//! `alert`, `confirm`, `prompt` and "leave this page?" stop a page until somebody answers. Nobody saw
//! them in a Chrome without a window, and agents had no way to: every later call on the tab waited
//! 30 s and failed (exploratory test 12/23). Captain answers for agents, as Playwright does, and says
//! so in the tab's console. In a window the person drives, the dialog is theirs.

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::super::cdp::CdpEvent;
use super::{Control, Session, err, guards};

#[derive(Debug, Clone)]
pub(super) struct Dialog {
    kind: String,
    message: String,
    /// What a prompt has in its box already.
    text: String,
}

/// OK to one question of the page, which the click that asks for it opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accept {
    /// From a page on this machine only: an agent's.
    Local,
    /// The person's own.
    Any,
}

/// A confirm or prompt, and whether the answer was OK.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answered {
    pub kind: String,
    pub ok: bool,
}

impl Dialog {
    /// OK where that is the only answer or what the caller asked for (leaving the page); Cancel to a
    /// question, whose OK may delete something.
    fn accepts(&self) -> bool {
        matches!(self.kind.as_str(), "alert" | "beforeunload")
    }

    fn asks(&self) -> bool {
        matches!(self.kind.as_str(), "confirm" | "prompt")
    }
}

impl Session {
    pub(super) fn on_dialog(&self, ev: &CdpEvent) {
        let Some(session) = ev.session.as_deref() else {
            return;
        };
        let text = |key: &str| {
            let v = ev.params.get(key).and_then(Value::as_str);
            v.unwrap_or_default().to_owned()
        };
        let dialog = Dialog {
            kind: text("type"),
            message: text("message"),
            text: text("defaultPrompt"),
        };
        if dialog.asks() && self.take_accept(session, &text("url")) {
            self.reply(session, &dialog, true);
            return;
        }
        // In a window an agent uses, a person may have clicked: theirs, until an agent needs the
        // page.
        let ours = !self.headed || (self.control() == Control::Agent && self.agent_acting());
        if ours {
            self.answer(session, &dialog);
            return;
        }
        let mut s = self.lock();
        if let Some(t) = s.tabs.values_mut().find(|t| t.session == session) {
            t.dialog = Some(dialog);
        }
        drop(s);
        self.changed.notify_waiters();
    }

    /// Whether the click under way asked for OK, once, and a page at `url` may have it. A frame of
    /// another site can ask too, in the middle of a local page.
    fn take_accept(&self, session: &str, url: &str) -> bool {
        let mut s = self.lock();
        let tab = s.tabs.values_mut().find(|t| t.session == session);
        match tab.and_then(|t| t.accept.take()) {
            Some(Accept::Any) => true,
            Some(Accept::Local) => guards::is_local(url),
            None => false,
        }
    }

    /// From here on [`Session::answered`] tells of this click only.
    pub(super) fn expect(&self, id: &str, accept: Option<Accept>) {
        if let Some(t) = self.lock().tabs.get_mut(id) {
            t.accept = accept;
            t.answered = None;
        }
    }

    pub(super) fn answered(&self, id: &str) -> Option<Answered> {
        self.lock().tabs.get(id).and_then(|t| t.answered.clone())
    }

    pub(super) fn in_dialog(&self, session: &str) -> bool {
        let s = self.lock();
        s.tabs
            .values()
            .any(|t| t.session == session && t.dialog.is_some())
    }

    /// A call the page answers only when no dialog holds it: the click that opened one is done.
    pub(super) async fn until_dialog(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Value, CaptainError> {
        let opened = async {
            loop {
                let changed = self.changed.notified();
                if session.is_some_and(|s| self.in_dialog(s)) {
                    return;
                }
                changed.await;
            }
        };
        tokio::select! {
            r = self.cdp.call(method, params, session) => r,
            () = opened => Ok(Value::Null),
            e = self.crash_of(session) => Err(e),
        }
    }

    pub(super) fn on_dialog_closed(&self, ev: &CdpEvent) {
        let mut s = self.lock();
        let of = |sid: &str| ev.session.as_deref() == Some(sid);
        if let Some(t) = s.tabs.values_mut().find(|t| of(&t.session)) {
            t.dialog = None;
        }
    }

    fn answer(&self, session: &str, d: &Dialog) {
        self.reply(session, d, d.accepts());
    }

    fn reply(&self, session: &str, d: &Dialog, accept: bool) {
        self.cdp.send(
            "Page.handleJavaScriptDialog",
            json!({ "accept": accept, "promptText": d.text }),
            Some(session),
        );
        let mut s = self.lock();
        let tab = s.tabs.values_mut().find(|t| t.session == session);
        if let Some(t) = tab.filter(|_| d.asks()) {
            t.answered = Some(Answered {
                kind: d.kind.clone(),
                ok: accept,
            });
        }
        drop(s);
        self.changed.notify_waiters();
        let with = if accept { "OK" } else { "Cancel" };
        self.note_console(
            session,
            "dialog".into(),
            format!("{} \"{}\": Quoll answered {with}", d.kind, d.message),
        );
    }

    /// The tab's session and target, once no dialog holds its page.
    pub(super) fn ready(&self, id: &str) -> Result<(String, String), CaptainError> {
        let at = self.tab_session(id)?;
        self.not_crashed(&at.0)?;
        let theirs = self.control() == Control::User;
        let open = {
            let mut s = self.lock();
            let dialog = s.tabs.get_mut(id).map(|t| &mut t.dialog);
            dialog.and_then(|d| if theirs { d.clone() } else { d.take() })
        };
        match open {
            Some(d) if theirs => Err(err(
                ErrorCode::Conflict,
                format!("the page waits in a dialog ({} \"{}\")", d.kind, d.message),
            )
            .with_hint("answer it in the browser window, or let Quoll: capi browser release")),
            Some(d) => {
                self.answer(&at.0, &d);
                Ok(at)
            }
            None => Ok(at),
        }
    }
}
