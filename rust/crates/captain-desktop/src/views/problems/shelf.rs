//! The reports noted so far, shared by the title bar (its count), the box and the list page.

use std::path::{Path, PathBuf};

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Global, WeakEntity};

use super::compose::Compose;
use crate::app::nav;
use crate::app::routes::Route;
use crate::app::shell::KEYS;
use crate::problems::store::{Problem, Problems};
use crate::t;
use crate::ui::parts;

#[derive(Debug)]
pub struct Shelf {
    pub files: Problems,
    /// Where the address to send words to is kept.
    pub home: PathBuf,
    pub list: Vec<Problem>,
    /// The PDF of exactly these reports; gone as soon as one changes.
    pub packed: Option<PathBuf>,
    /// The open box: a second press must not stack another on it.
    pub open: Option<WeakEntity<Compose>>,
}

impl Shelf {
    fn new(captain_home: &Path) -> Self {
        let files = Problems::new(captain_home);
        Self {
            list: files.list(),
            files,
            home: captain_home.to_owned(),
            packed: None,
            open: None,
        }
    }

    /// Reads the list again after a change.
    pub fn changed(&mut self, cx: &mut Context<Self>) {
        self.list = self.files.list();
        // An old PDF, also one of an earlier day, may hold what the person has just taken out.
        self.files.delete_pdfs();
        self.packed = None;
        cx.notify();
    }

    /// Reads the list again after words went out; the PDF still shows the same.
    pub fn sent(&mut self, cx: &mut Context<Self>) {
        self.list = self.files.list();
        cx.notify();
    }
}

struct Handle(Entity<Shelf>);

impl Global for Handle {}

/// Uses the reports under the real Captain home. Without this call (tests, driver scripts) they
/// go to a scratch directory.
pub fn install(captain_home: &Path, cx: &mut App) {
    let shelf = cx.new(|_| Shelf::new(captain_home));
    cx.set_global(Handle(shelf));
}

pub fn shelf(cx: &mut App) -> Entity<Shelf> {
    if !cx.has_global::<Handle>() {
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("captain-desktop-problems-{}-{n}", std::process::id());
        install(&std::env::temp_dir().join(name), cx);
    }
    cx.global::<Handle>().0.clone()
}

/// The title bar's 报告问题, and the number noted so far, which opens the list.
pub fn buttons(cx: &mut App) -> impl IntoElement + use<> {
    let n = shelf(cx).read(cx).list.len();
    h_flex()
        .gap_1()
        .child(parts::with_keys(
            "report-problem-keys",
            parts::secondary("report-problem", t!("报告问题", "Report a problem"), cx)
                .on_click(|_, window, cx| super::compose::open(window, cx)),
            t!(
                "截下现在这个窗口，记一句话",
                "Take a picture of this window and say what is wrong"
            ),
            parts::key(KEYS[5]),
        ))
        .when(n > 0, |b| {
            b.child(
                parts::secondary("problem-count", n.to_string(), cx)
                    .tooltip(t!("看记下的问题", "See the noted problems"))
                    .on_click(|_, _, cx| nav::go(Route::Problems, cx)),
            )
        })
}
