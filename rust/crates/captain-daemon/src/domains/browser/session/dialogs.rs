//! `alert`, `confirm`, `prompt` and "leave this page?" stop a page until somebody answers. Nobody saw
//! them in a Chrome without a window, and agents had no way to: every later call on the tab waited
//! 30 s and failed (exploratory test 12/23). Captain answers for agents, as Playwright does, and says
//! so in the tab's console. In a window the person drives, the dialog is theirs.

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::super::cdp::CdpEvent;
use super::{Control, Session, err};

#[derive(Debug, Clone)]
pub(super) struct Dialog {
    kind: String,
    message: String,
}

impl Dialog {
    /// OK where that is the only answer or what the caller asked for (leaving the page); Cancel to a
    /// question, whose OK may delete something.
    fn accepts(&self) -> bool {
        matches!(self.kind.as_str(), "alert" | "beforeunload")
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
        };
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
        let accept = d.accepts();
        self.cdp.send(
            "Page.handleJavaScriptDialog",
            json!({ "accept": accept }),
            Some(session),
        );
        let with = if accept { "OK" } else { "Cancel" };
        self.note_console(
            session,
            "dialog".into(),
            format!("{} \"{}\": Captain answered {with}", d.kind, d.message),
        );
    }

    /// The tab's session and target, once no dialog holds its page.
    pub(super) fn ready(&self, id: &str) -> Result<(String, String), CaptainError> {
        let at = self.tab_session(id)?;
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
            .with_hint("answer it in the browser window, or let Captain: capi browser release")),
            Some(d) => {
                self.answer(&at.0, &d);
                Ok(at)
            }
            None => Ok(at),
        }
    }
}
