//! The check on a task's 工作区 tab: read-only, and followed while it is on screen.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use captain_client::CallOptions;
use gpui_kit::{Context, Entity, FocusHandle, ScrollHandle, Task, px};
use serde::Deserialize;
use serde_json::{Value, json};

use super::commands::Check;
use super::entries::{Entry, Verdict, entries, verdicts};
use super::log::{Log, told};
use crate::store::Store;
use crate::store::live::Reply;

/// How often a verifier at work is looked at again.
pub(super) const EVERY: Duration = Duration::from_secs(1);
/// One piece of a log.
const PIECE: u64 = 1024 * 1024;
/// The most `run.steps` gives at once.
const STEPS: u64 = 1000;
/// The page is at its end up to a rounding error. No more: a slow scroll up must get away.
const NEAR: f32 = 1.;

/// How far one verifier's log was read.
#[derive(Debug, Default)]
pub(super) struct Seen {
    pub log: Log,
    offset: u64,
    /// Its log is a terminal's picture (Codex): the daemon tells the steps, from the session file.
    pictured: bool,
    /// Read to its end, and the run is over.
    pub whole: bool,
    /// The last try to read it failed.
    pub failed: bool,
}

impl Seen {
    /// Read, and there was nothing in it that tells what the agent did.
    fn says_nothing(&self) -> bool {
        self.pictured || (self.offset > 0 && self.log.items.is_empty())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Piece {
    data: String,
    offset: u64,
    next_offset: u64,
    eof: bool,
}

pub struct CheckView {
    pub(super) store: Entity<Store>,
    pub(super) task: String,
    pub(super) shown: bool,
    picked: Option<String>,
    pub(super) verdicts: Vec<Verdict>,
    /// The store's news when the verdicts were read.
    verdicts_at: Option<(u64, u64)>,
    pub(super) logs: HashMap<String, Seen>,
    /// Steps and check commands unfolded by a click: of which run or check, and the place.
    pub(super) open: HashSet<(String, usize)>,
    pub(super) scroll: ScrollHandle,
    /// The next picture leaves the page where it is: the person unfolded a step to read it.
    stay: bool,
    pub(super) focus: FocusHandle,
    reading: Option<Task<()>>,
    /// The check commands that run now, and those of each check that is over, by its key.
    pub(super) now: Vec<Check>,
    pub(super) before: HashMap<String, Vec<Check>>,
    pub(super) following: Option<Task<()>>,
}

impl std::fmt::Debug for CheckView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckView")
            .field("task", &self.task)
            .field("shown", &self.shown)
            .finish_non_exhaustive()
    }
}

impl CheckView {
    pub fn new(store: Entity<Store>, task: String, cx: &mut Context<Self>) -> Self {
        Self {
            store,
            task,
            shown: false,
            picked: None,
            verdicts: Vec::new(),
            verdicts_at: None,
            logs: HashMap::new(),
            open: HashSet::new(),
            scroll: ScrollHandle::new(),
            stay: false,
            focus: cx.focus_handle(),
            reading: None,
            now: Vec::new(),
            before: HashMap::new(),
            following: None,
        }
    }

    /// Its keys go here, not to the terminal it covers.
    #[must_use]
    pub const fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// It came on screen, or left it: nothing is read for a page nobody looks at.
    pub fn show(&mut self, on: bool, cx: &mut Context<Self>) {
        if !on {
            (self.shown, self.reading, self.following) = (false, None, None);
        } else if !self.shown {
            self.shown = true;
            self.scroll.scroll_to_bottom();
            self.changed(cx);
        }
    }

    /// The person came back to the page: it shows the newest check again.
    pub fn again(&mut self) {
        self.picked = None;
    }

    /// The store has news.
    pub fn changed(&mut self, cx: &mut Context<Self>) {
        if !self.shown {
            return;
        }
        let data = self.store.read(cx).data();
        let news = (data.news("task"), data.news("run"));
        if self.verdicts_at != Some(news) {
            self.verdicts_at = Some(news);
            self.read_verdicts(cx);
        }
        self.follow_commands(cx);
        self.read_on(cx);
        cx.notify();
    }

    pub(super) fn call(&self, method: &str, params: &Value, cx: &Context<Self>) -> Task<Reply> {
        let store = self.store.read(cx);
        store.call(method, params, &CallOptions::default(), cx)
    }

    fn read_verdicts(&mut self, cx: &mut Context<Self>) {
        let reply = self.call("verdict.list", &json!({"taskId": self.task}), cx);
        cx.spawn(async move |this, cx| {
            let got = verdicts(&reply.await);
            let _ = this.update(cx, |this, cx| match got {
                Some(v) if v != this.verdicts => {
                    this.verdicts = v;
                    this.read_on(cx);
                    cx.notify();
                }
                Some(_) => {}
                // Read again at the next change.
                None => this.verdicts_at = None,
            });
        })
        .detach();
    }

    pub(super) fn entries(&self, cx: &Context<Self>) -> Vec<Entry> {
        let past = entries(self.store.read(cx).data(), &self.task, &self.verdicts);
        let now = (!self.now.is_empty()).then(Entry::commands_now);
        now.into_iter().chain(past).collect()
    }

    /// The one on screen: the person's pick, else the newest.
    pub(super) fn chosen<'a>(&self, all: &'a [Entry]) -> Option<&'a Entry> {
        let picked = self.picked.as_ref();
        let mine = picked.and_then(|p| all.iter().find(|e| e.key == *p));
        mine.or_else(|| all.first())
    }

    pub(super) fn pick(&mut self, key: String, cx: &mut Context<Self>) {
        self.picked = Some(key);
        self.reading = None;
        self.scroll.scroll_to_bottom();
        self.read_on(cx);
        cx.notify();
    }

    pub(super) fn toggle(&mut self, step: (String, usize), cx: &mut Context<Self>) {
        if !self.open.remove(&step) {
            self.open.insert(step);
        }
        self.stay = true;
        cx.notify();
    }

    /// Reads the chosen log on: piece after piece up to its end, then once a second while its
    /// verifier works.
    fn read_on(&mut self, cx: &mut Context<Self>) {
        if !self.shown {
            return;
        }
        let all = self.entries(cx);
        let Some(e) = self.chosen(&all) else {
            return;
        };
        self.read_commands(e, cx);
        let (Some(run), live, None) = (e.run.clone(), e.live, &self.reading) else {
            return;
        };
        let seen = self.logs.entry(run.clone()).or_default();
        if seen.whole {
            return;
        }
        let params = json!({"id": run, "offset": seen.offset, "limit": PIECE});
        let reply = self.call("run.log", &params, cx);
        let steps = json!({"id": run, "limit": STEPS});
        self.reading = Some(cx.spawn(async move |this, cx| {
            let got = reply.await.ok();
            let got = got.and_then(|v| serde_json::from_value::<Piece>(v).ok());
            let more = this.update(cx, |this, cx| this.got(&run, got, live, cx));
            if !more.unwrap_or(false) {
                let told = this.update(cx, |this, cx| {
                    let ask = this.logs.get(&run).is_some_and(Seen::says_nothing);
                    ask.then(|| this.call("run.steps", &steps, cx))
                });
                if let Ok(Some(told)) = told
                    && let Ok(answer) = told.await
                {
                    let _ = this.update(cx, |this, cx| this.told(&run, &answer, cx));
                }
                cx.background_executor().timer(EVERY).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                this.read_on(cx);
            });
        }));
    }

    /// A reader at the end stays there, whatever made the page longer or its window smaller: the
    /// verdict came below the edge (Mac mini 12/24). Asked as the page is drawn, when the sizes are
    /// still those the reader saw.
    pub(super) fn stick(&mut self) {
        let at_the_end = self.scroll.max_offset().y + self.scroll.offset().y <= px(NEAR);
        if !std::mem::take(&mut self.stay) && at_the_end {
            self.scroll.scroll_to_bottom();
        }
    }

    fn told(&mut self, run: &str, answer: &Value, cx: &mut Context<Self>) {
        let items = told::items(answer);
        let Some(seen) = self.logs.get_mut(run).filter(|s| s.log.items != items) else {
            return;
        };
        seen.pictured = true;
        seen.log.items = items;
        cx.notify();
    }

    /// Whether there is more to read at once.
    fn got(&mut self, run: &str, piece: Option<Piece>, live: bool, cx: &mut Context<Self>) -> bool {
        let seen = self.logs.entry(run.to_owned()).or_default();
        let bytes = piece.and_then(|p| Some((STANDARD.decode(&p.data).ok()?, p)));
        let Some((bytes, piece)) = bytes else {
            if !std::mem::replace(&mut seen.failed, true) {
                cx.notify();
            }
            return false;
        };
        if piece.offset != seen.offset {
            // Shorter than what was read: the log began anew.
            *seen = Seen::default();
            return true;
        }
        let news = seen.log.push(&bytes) | std::mem::take(&mut seen.failed);
        seen.offset = piece.next_offset;
        seen.whole = piece.eof && !live;
        if news || seen.whole {
            cx.notify();
        }
        !piece.eof
    }
}
