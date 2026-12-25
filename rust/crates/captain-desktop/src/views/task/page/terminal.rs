//! What fills the page's terminal: the attach to a live run, the replay of an ended one, and both
//! again after a reconnect.

use captain_client::{CallOptions, ClientOptions, Env, TermEvent};
use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::Context;

use super::super::replay::{self, After};
use super::super::shells;
use super::super::talk;
use super::{Pane, TaskPage};
use crate::store::Store;
use crate::term::pane::Connect;
use crate::term::source::Source;

/// Attaches to a live run's terminal. A fake store (tests) has no daemon behind it: attaching anyway
/// reached whatever daemon runs on the machine, on a Mac the person's own.
pub(super) fn attach(run: &str, store: &Store) -> Connect {
    if !store.is_live() {
        return Box::new(|_, _| Err("no daemon".into()));
    }
    let id = run.to_owned();
    let opts = ClientOptions::from_env(&Env::from_process()).map_err(|e| e.to_string());
    Box::new(move |cols, rows| opts.and_then(|o| Source::attach(&o, &id, cols, rows)))
}

impl TaskPage {
    /// Puts a run's terminal on screen.
    pub(super) fn put(&mut self, pane: Pane, cx: &mut Context<Self>) {
        let (area, dir) = (self.area.take(), pane.dir.clone());
        self.area = Some(shells::show(
            area,
            pane.first.clone(),
            &self.opened,
            dir,
            cx,
        ));
        self.pane = Some(pane);
    }

    /// Opened while the daemon was down, the terminal had nothing to show, and it stayed so until
    /// the app restarted: after a reconnect it is filled again (Mac mini 12/22). A terminal that
    /// was attached before comes back by itself (`term/reconnect.rs`).
    pub(super) fn terminal_again(&mut self, cx: &mut Context<Self>) {
        let connects = self.store.read(cx).data().connects;
        if std::mem::replace(&mut self.connects, connects) == connects {
            return;
        }
        let Some(p) = &self.pane else {
            return;
        };
        if p.unread {
            self.replay(cx);
        } else if p.first.read(cx).missed() {
            let connect = attach(&p.run, self.store.read(cx));
            p.first.update(cx, |t, cx| t.connect_again(connect, cx));
        }
    }

    /// Reads the ended run's last screen into its pane.
    pub(super) fn replay(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self
            .next
            .as_ref()
            .or(self.pane.as_ref())
            .map(|p| p.run.clone())
        else {
            return;
        };
        let data = self.store.read(cx).data();
        let Some(r) = data.runs.get(&run) else {
            return;
        };
        let (state, exit_code) = (r.state.clone(), r.exit_code);
        let by_person = r.stopped_by_person();
        let after = data.node(&self.opened).map_or(After::Start, |n| {
            After::of(n, talk::talk(n, r, true).is_some())
        });
        self.replays += 1;
        let turn = self.replays;
        cx.spawn(async move |this, cx| {
            let call = async |method, params| {
                let sent = this.update(cx, |this, cx| {
                    let store = this.store.read(cx);
                    store.call(method, &params, &CallOptions::default(), cx)
                });
                match sent {
                    Ok(reply) => reply.await,
                    Err(_) => Err(CaptainError::new(ErrorCode::Internal, "the page is gone")),
                }
            };
            let got = replay::load(call, &run, &state, exit_code).await;
            let _ = this.update(cx, |this, cx| {
                if this.replays != turn {
                    return;
                }
                if let Some(next) = this.next.take_if(|p| p.run == run) {
                    this.put(next, cx);
                }
                let Some(p) = this.pane.as_mut().filter(|p| p.run == run) else {
                    return;
                };
                p.unread = got.is_err();
                let note = if p.unread {
                    String::new()
                } else {
                    replay::end_line(&state, by_person, after)
                };
                let events = got.unwrap_or_else(|e| replay::unread(&e, &state, exit_code));
                p.first.update(cx, |t, cx| {
                    // A clean screen: an earlier try may have left its reason there.
                    t.feed(TermEvent::Output(b"\x1bc".to_vec()), cx);
                    t.feed_ended(events, &note, cx);
                });
                cx.notify();
            });
        })
        .detach();
    }
}
