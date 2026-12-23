//! Right-click menus, the same everywhere (DESKTOP-PLAN §4): each item has a one-key shortcut shown
//! beside it, separators group items, and a dangerous item asks again before it runs. A page builds
//! a [`Menu`] (plain data, unit-testable) and attaches it with [`MenuExt::captain_menu`]; the
//! same keys work on the focused element while the menu is closed, as the TUI's `m` menu keys do.

/// One entry of a menu. `id` is what the page's handler matches on and what driver scripts click
/// (`menu-<id>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: &'static str,
    pub label: String,
    /// Lower-case letter or digit; shown upper-case.
    pub key: Option<char>,
    pub disabled: bool,
    /// Why a greyed item does nothing, shown under its label.
    pub why_disabled: Option<String>,
    /// Asks "确定要…？" before the handler runs (delete, cancel, reset).
    pub confirm: Option<String>,
    /// The confirm dialog's OK button ("彻底删除"); the item's label when unset.
    pub confirm_button: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Item(Item),
    Separator,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Menu {
    pub entries: Vec<Entry>,
}

impl Menu {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn item(mut self, id: &'static str, label: impl Into<String>, key: Option<char>) -> Self {
        self.entries.push(Entry::Item(Item {
            id,
            label: label.into(),
            key: key.map(|k| k.to_ascii_lowercase()),
            disabled: false,
            why_disabled: None,
            confirm: None,
            confirm_button: None,
        }));
        self
    }

    /// The last item asks `question` before it runs.
    #[must_use]
    pub fn confirm(mut self, question: impl Into<String>) -> Self {
        if let Some(Entry::Item(i)) = self.entries.last_mut() {
            i.confirm = Some(question.into());
        }
        self
    }

    /// The last item asks `question`, and its OK button says `button`.
    #[must_use]
    pub fn confirm_with(mut self, question: impl Into<String>, button: impl Into<String>) -> Self {
        if let Some(Entry::Item(i)) = self.entries.last_mut() {
            i.confirm = Some(question.into());
            i.confirm_button = Some(button.into());
        }
        self
    }

    /// The last item shows greyed out and does nothing.
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        if let Some(Entry::Item(i)) = self.entries.last_mut() {
            i.disabled = disabled;
        }
        self
    }

    /// The last item shows greyed out, does nothing, and says why under its label.
    #[must_use]
    pub fn disabled_because(mut self, why: Option<String>) -> Self {
        if let Some(Entry::Item(i)) = self.entries.last_mut() {
            i.disabled = why.is_some();
            i.why_disabled = why;
        }
        self
    }

    #[must_use]
    pub fn separator(mut self) -> Self {
        if !matches!(self.entries.last(), None | Some(Entry::Separator)) {
            self.entries.push(Entry::Separator);
        }
        self
    }

    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.entries.iter().filter_map(|e| match e {
            Entry::Item(i) => Some(i),
            Entry::Separator => None,
        })
    }

    /// The enabled item a key press picks.
    #[must_use]
    pub fn by_key(&self, key: &str) -> Option<&Item> {
        let mut chars = key.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return None;
        };
        let c = c.to_ascii_lowercase();
        self.items().find(|i| i.key == Some(c) && !i.disabled)
    }

    /// Two items on one key would make the second unreachable: a page's test should call this.
    #[must_use]
    pub fn clashing_keys(&self) -> Vec<char> {
        let mut seen = std::collections::HashSet::new();
        self.items()
            .filter_map(|i| i.key)
            .filter(|k| !seen.insert(*k))
            .collect()
    }
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use attach::{Build, MenuExt, Pick, choose};

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod attach {
    use std::rc::Rc;

    use gpui_kit::base::actions::Cancel;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::component::dialog::DialogFooter;
    use gpui_kit::component::h_flex;
    use gpui_kit::component::menu::{ContextMenu, ContextMenuExt as _, PopupMenuItem};
    use gpui_kit::prelude::*;
    use gpui_kit::{App, KeyDownEvent, SharedString, Window, div, px};

    /// A greyed item's reason wraps rather than widening the whole menu.
    const WHY_MAX_W: f32 = 260.0;

    use super::{Entry, Item, Menu};
    use crate::ui::parts;
    use crate::ui::tone::Tone;

    /// What runs when an item is picked (after its confirmation, if it has one).
    pub type Pick = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;

    /// Makes the menu when it is opened or a key asks for it. An empty one does not open.
    pub type Build = Rc<dyn Fn(&App) -> Rc<Menu>>;

    /// Picks an item, asking first if it wants that: what a click on its row does, and what a button
    /// for the same thing calls.
    pub fn choose(item: &Item, pick: &Pick, window: &mut Window, cx: &mut App) {
        let Some(question) = item.confirm.clone() else {
            pick(item.id, window, cx);
            return;
        };
        ask(question, item, None, pick, window, cx);
    }

    /// [`choose`] for an item of `build`'s menu, whose question can go out of date while it is open.
    fn choose_from(build: &Build, item: &Item, pick: &Pick, window: &mut Window, cx: &mut App) {
        let Some(question) = item.confirm.clone() else {
            pick(item.id, window, cx);
            return;
        };
        ask(question, item, Some(Rc::clone(build)), pick, window, cx);
    }

    /// Runs the confirmed `asked`, or asks again when what it asks has changed since: "delete X?"
    /// also deleted, for good, a subtask that an agent added while the person read the question
    /// (exploratory test 12/23).
    fn confirmed(asked: &Item, build: &Build, pick: &Pick, window: &mut Window, cx: &mut App) {
        let now = build(cx).items().find(|i| i.id == asked.id).cloned();
        let changed = now.and_then(|i| {
            let q = i.confirm.clone().filter(|_| i.confirm != asked.confirm)?;
            Some((q, i))
        });
        let Some((question, item)) = changed else {
            pick(asked.id, window, cx);
            return;
        };
        let question = crate::tf!(
            "刚刚有变化，请再看一次：{question}",
            "This has just changed, please look again: {question}"
        );
        ask(question, &item, Some(Rc::clone(build)), pick, window, cx);
    }

    fn ask(
        question: String,
        item: &Item,
        build: Option<Build>,
        pick: &Pick,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (asked, then) = (item.clone(), Rc::clone(pick));
        let pick: Pick = Rc::new(move |id, window, cx| {
            let Some(build) = build.clone() else {
                then(id, window, cx);
                return;
            };
            let (asked, then) = (asked.clone(), Rc::clone(&then));
            // After this dialog has closed, or closing it would close the one that asks again.
            window.defer(cx, move |window, cx| {
                confirmed(&asked, &build, &then, window, cx);
            });
        });
        let id = item.id;
        // The OK button repeats the entry ("停止 run"), so the person reads what they confirm.
        let ok = SharedString::from(
            item.confirm_button
                .clone()
                .unwrap_or_else(|| item.label.clone()),
        );
        // "取消 / 取消任务" side by side: which one leaves the task alone?
        let back = if item.id == "cancel" {
            crate::t!("不取消", "Keep it")
        } else {
            crate::t!("取消", "Cancel")
        };
        // The dialog runs its OK on Enter whichever button has the focus: with the ring on 取消,
        // Enter deleted the task (exploratory test 12/22). So Enter asks where the focus is; it
        // starts on 取消, and Tab moves it.
        let ok_focus = cx.focus_handle();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let (clicked, entered) = (Rc::clone(&pick), Rc::clone(&pick));
            let focus = ok_focus.clone();
            alert
                .title(SharedString::from(question.clone()))
                .on_ok(move |_, window, cx| {
                    if focus.is_focused(window) {
                        entered(id, window, cx);
                    }
                    true
                })
                .footer(
                    DialogFooter::new()
                        .child(
                            parts::secondary("cancel", back, cx)
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            parts::primary("ok", ok.clone())
                                .track_focus(&ok_focus)
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    clicked(id, window, cx);
                                }),
                        ),
                )
        });
    }

    fn row(item: &Item, cx: &App) -> impl IntoElement + use<> {
        let key = item.key.map(|k| k.to_ascii_uppercase().to_string());
        let why = item.why_disabled.clone().map(|w| {
            div()
                .text_xs()
                .max_w(px(WHY_MAX_W))
                .text_color(Tone::Muted.hsla(cx))
                .child(w)
        });
        h_flex()
            .w_full()
            .gap_4()
            .child(div().flex_1().child(item.label.clone()).children(why))
            .children(key.map(|k| div().text_xs().text_color(Tone::Muted.hsla(cx)).child(k)))
    }

    pub trait MenuExt: InteractiveElement + ParentElement + Styled + Sized {
        /// Right-click opens `menu`; its one-key shortcuts work while it is open and while this
        /// element (or something in it other than a text box) has focus.
        fn captain_menu(self, menu: Rc<Menu>, pick: Pick) -> ContextMenu<Self> {
            self.captain_menu_with(Rc::new(move |_| Rc::clone(&menu)), pick)
        }

        /// [`Self::captain_menu`] for a menu that takes work to make, or that many rows have: one
        /// made for every row on every redraw took most of a key press with many tasks (12/22).
        fn captain_menu_with(self, build: Build, pick: Pick) -> ContextMenu<Self> {
            let (keys, keys_pick) = (Rc::clone(&build), Rc::clone(&pick));
            self.on_key_down(move |ev: &KeyDownEvent, window, cx| {
                let m = &ev.keystroke.modifiers;
                if m.control || m.alt || m.platform || m.function {
                    return;
                }
                // A letter typed into a text box inside this element is text, not a shortcut
                // (Mac mini 12/21: `c` in a task title opened the comment box, `d` asked to delete).
                if crate::ui::typing::in_box(window) {
                    return;
                }
                if let Some(item) = keys(cx).by_key(&ev.keystroke.key) {
                    cx.stop_propagation();
                    // Closes the menu if it is open (the key came through its focus).
                    window.dispatch_action(Box::new(Cancel), cx);
                    choose_from(&keys, item, &keys_pick, window, cx);
                }
            })
            .context_menu(move |mut popup, _, cx| {
                for entry in &build(cx).entries {
                    popup = match entry {
                        Entry::Separator => popup.separator(),
                        Entry::Item(item) => {
                            let (shown, clicked) = (item.clone(), item.clone());
                            let (build, pick) = (Rc::clone(&build), Rc::clone(&pick));
                            let label = SharedString::from(item.label.clone());
                            popup.item(
                                PopupMenuItem::element(move |_, cx| row(&shown, cx))
                                    .accessibility_label(label)
                                    .disabled(item.disabled)
                                    .on_click(move |_, window, cx| {
                                        choose_from(&build, &clicked, &pick, window, cx);
                                    }),
                            )
                        }
                    };
                }
                popup
            })
        }
    }

    impl<E: InteractiveElement + ParentElement + Styled + Sized> MenuExt for E {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_pick_enabled_items_and_clashes_are_found() {
        let m = Menu::new()
            .item("stop", "停止", Some('S'))
            .separator()
            .separator()
            .item("delete", "删除", Some('d'))
            .confirm("确定删除这个任务？")
            .item("verify", "验证", Some('v'))
            .disabled(true);
        assert_eq!(m.entries.len(), 4, "double separator collapses");
        assert_eq!(m.by_key("s").map(|i| i.id), Some("stop"));
        assert_eq!(m.by_key("D").map(|i| i.confirm.is_some()), Some(true));
        assert_eq!(m.by_key("v"), None, "disabled");
        assert_eq!(m.by_key("enter"), None);
        assert!(m.clashing_keys().is_empty());
        let bad = m.item("start", "开始", Some('s'));
        assert_eq!(bad.clashing_keys(), ['s']);
        assert_eq!(Menu::new().separator().entries.len(), 0);
    }
}
