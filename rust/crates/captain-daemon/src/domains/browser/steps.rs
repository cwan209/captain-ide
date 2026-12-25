//! `browser.do`: steps written as a person would say them, on elements by their name. Half the
//! agents wrote a click-by-name helper of their own around snapshot and click, each with a sleep.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::params::{ClickParams, DialogAnswer, DoParams, GotoParams, PressParams, ShotParams};
use super::session::Session;
use super::snapshot::Named;
use super::{Browser, TypeParams, err};
use crate::domain::Call;

/// How long a step waits for its element or text.
const WITHIN: Duration = Duration::from_secs(8);
/// Several of one name stay several, unless the page is still being drawn.
const SEVERAL_WITHIN: Duration = Duration::from_secs(2);
const AGAIN: Duration = Duration::from_millis(150);

/// Nothing to write in, whatever its name.
const NO_FIELDS: [&str; 10] = [
    "button",
    "link",
    "checkbox",
    "radio",
    "tab",
    "switch",
    "option",
    "menuitem",
    "clickable",
    "DisclosureTriangle",
];

const HOW: &str = "steps: \"click <name>\", \"accept <name>\", \"type <field> = <text>\", \"press <key>\", \"see <text>\", \"gone <text>\", \"goto <url>\", \"picture\"";

#[derive(Debug, PartialEq, Eq)]
enum Step<'a> {
    Click { name: &'a str, accept: bool },
    Type { field: &'a str, text: &'a str },
    Press { key: &'a str, shift: bool },
    See { text: &'a str, gone: bool },
    Goto(&'a str),
    Picture,
}

/// Agents like to quote a name inside the step.
fn bare(s: &str) -> &str {
    let s = s.trim();
    ['"', '\'']
        .iter()
        .find_map(|q| s.strip_prefix(*q)?.strip_suffix(*q))
        .unwrap_or(s)
}

fn parse(step: &str) -> Option<Step<'_>> {
    let step = step.trim();
    let (verb, rest) = step.split_once(char::is_whitespace).unwrap_or((step, ""));
    let what = bare(rest);
    let verb = verb.to_ascii_lowercase();
    if what.is_empty() {
        return (verb == "picture").then_some(Step::Picture);
    }
    Some(match verb.as_str() {
        "click" | "accept" => Step::Click {
            name: what,
            accept: verb == "accept",
        },
        "type" => {
            // Nothing after the sign empties the field.
            let (field, text) = rest
                .split_once(" = ")
                .or_else(|| rest.trim_end().strip_suffix(" =").map(|f| (f, "")))?;
            Step::Type {
                field: bare(field),
                text: bare(text),
            }
        }
        "press" => {
            let key = what.strip_prefix("Shift+");
            Step::Press {
                key: key.unwrap_or(what),
                shift: key.is_some(),
            }
        }
        "see" | "gone" => Step::See {
            text: what,
            gone: verb == "gone",
        },
        "goto" => Step::Goto(what),
        _ => return None,
    })
}

/// Line breaks depend on the width.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Upper case is often only style.
fn plain(s: &str) -> String {
    one_line(s).to_lowercase()
}

/// Whether `text` is among the `words` of the page. For `gone` as it is written, or all in upper
/// case as styles show it: a form's "Message" is gone though "Your message is sent" stands there.
fn shows(words: &str, text: &str, gone: bool) -> bool {
    if gone {
        let (words, text) = (one_line(words), one_line(text));
        words.contains(&text) || words.contains(&text.to_uppercase())
    } else {
        plain(words).contains(&plain(text))
    }
}

/// Why no element was picked.
#[derive(Debug, PartialEq, Eq)]
enum Miss {
    None,
    /// In their order on the page.
    Several(Vec<Named>),
}

/// The elements that `name` fits best: the whole name, else its beginning, else a part of it.
fn best<'a>(all: &[&'a Named], name: &str) -> Vec<&'a Named> {
    let fits: [fn(&str, &str) -> bool; 3] =
        [|a, b| a == b, |a, b| a.starts_with(b), |a, b| a.contains(b)];
    for fit in fits {
        let hits: Vec<&Named> = all
            .iter()
            .copied()
            .filter(|e| fit(&plain(&e.name), name))
            .collect();
        if !hits.is_empty() {
            return hits;
        }
    }
    Vec::new()
}

fn find(all: &[Named], what: &str, field: bool) -> Result<u32, Miss> {
    let all: Vec<&Named> = all
        .iter()
        .filter(|e| !field || !NO_FIELDS.contains(&e.role.as_str()))
        .collect();
    let what = plain(what);
    let mut hits = best(&all, &what);
    let mut at = None;
    let mut name = what.as_str();
    if hits.is_empty()
        && let Some((n, i)) = what.rsplit_once(" #")
        && let Ok(i) = i.parse::<usize>()
    {
        (name, at) = (n, i.checked_sub(1));
        hits = best(&all, name);
    }
    if hits.is_empty()
        && let Some((kind, n)) = name.split_once(' ')
    {
        let of_kind: Vec<&Named> = all
            .iter()
            .copied()
            .filter(|e| e.role.eq_ignore_ascii_case(kind))
            .collect();
        hits = best(&of_kind, n);
    }
    if let Some(i) = at {
        return hits.get(i).map(|e| e.n).ok_or(Miss::None);
    }
    // A card that can be clicked and the button in it: the button is what a name is given to.
    let real: Vec<&Named> = hits
        .iter()
        .copied()
        .filter(|e| e.role != "clickable")
        .collect();
    match (hits.as_slice(), real.as_slice()) {
        ([], _) => Err(Miss::None),
        ([one], _) | (_, [one]) => Ok(one.n),
        (many, _) => Err(Miss::Several(many.iter().map(|e| (*e).clone()).collect())),
    }
}

/// The tabs that came since `there`, of whoever has `tab`: a link opened them, and the steps after
/// it waited for the new page in the old tab.
fn opened(s: &Session, tab: &str, there: &HashSet<String>) -> Vec<String> {
    let of = s.tab(tab).map(|t| t.run_id).unwrap_or_default();
    s.tabs()
        .into_iter()
        .filter(|t| t.run_id == of && !there.contains(&t.id))
        .map(|t| t.id)
        .collect()
}

/// The page is not there yet; nothing was done.
fn not_yet(e: &CaptainError) -> bool {
    [
        "is disabled",
        "is covered by",
        "is not visible",
        "is no longer on the page",
        "latest snapshot",
    ]
    .iter()
    .any(|m| e.body.message.contains(m))
}

impl Browser {
    /// Acts on the element of that name once it is there and can be used.
    async fn on_named(
        &self,
        call: &Call,
        tab: &str,
        step: &Step<'_>,
        name: &str,
    ) -> Result<(), CaptainError> {
        let start = Instant::now();
        let field = matches!(step, Step::Type { .. });
        loop {
            let all = self.tab_session(call, tab).await?.named(tab).await?;
            let mut within = WITHIN;
            let mut several = Vec::new();
            let mut e = match find(&all, name, field) {
                Ok(n) => match self.act(call, tab, step, format!("e{n}")).await {
                    Err(e) if not_yet(&e) => e,
                    r => return r,
                },
                Err(Miss::None) => {
                    let what = if field { "field" } else { "element" };
                    err(
                        ErrorCode::NotFound,
                        format!("the page has no {what} of that name"),
                    )
                }
                Err(Miss::Several(them)) => {
                    within = SEVERAL_WITHIN;
                    let n = them.len();
                    several = them;
                    err(
                        ErrorCode::Conflict,
                        format!("{n} elements have that name: add which one, \"{name} #2\""),
                    )
                }
            };
            if start.elapsed() >= within {
                if !several.is_empty() {
                    let which = self
                        .tab_session(call, tab)
                        .await?
                        .apart(tab, &several)
                        .await;
                    e.body.message = format!("{}\n{which}", e.body.message);
                }
                return Err(e);
            }
            tokio::time::sleep(AGAIN).await;
        }
    }

    async fn act(
        &self,
        call: &Call,
        tab: &str,
        step: &Step<'_>,
        r: String,
    ) -> Result<(), CaptainError> {
        let tab = tab.to_owned();
        match step {
            Step::Type { text, .. } => {
                let p = TypeParams {
                    tab,
                    r,
                    text: (*text).to_owned(),
                    submit: None,
                };
                self.type_text(p, call).await?;
            }
            Step::Click { accept, .. } => {
                let dialog = accept.then_some(DialogAnswer::Accept);
                let out = self.click(ClickParams { tab, r, dialog }, call).await?;
                if !accept && out.pointer("/dialog/answer") == Some(&json!("cancel")) {
                    return Err(err(
                        ErrorCode::Conflict,
                        "the page asked a question and was told no; \"accept <name>\" clicks and says yes",
                    ));
                }
            }
            _ => {}
        }
        Ok(())
    }

    async fn see(
        &self,
        call: &Call,
        tab: &str,
        text: &str,
        gone: bool,
    ) -> Result<(), CaptainError> {
        let deadline = Instant::now() + WITHIN;
        loop {
            let s = self.tab_session(call, tab).await?;
            if shows(&s.words(tab).await?, text, gone) != gone {
                return Ok(());
            }
            if Instant::now() >= deadline {
                let is = if gone { "still" } else { "not" };
                return Err(err(
                    ErrorCode::NotFound,
                    format!("this text is {is} on the page"),
                ));
            }
            tokio::time::sleep(AGAIN).await;
        }
    }

    async fn step(
        &self,
        call: &Call,
        tab: &str,
        step: &Step<'_>,
    ) -> Result<Option<Value>, CaptainError> {
        let to = tab.to_owned();
        match step {
            Step::Click { name, .. } | Step::Type { field: name, .. } => {
                self.on_named(call, tab, step, name).await?;
            }
            Step::Press { key, shift } => {
                let p = PressParams {
                    tab: to,
                    key: (*key).to_owned(),
                    shift: Some(*shift),
                };
                self.press(p, call).await?;
            }
            Step::See { text, gone } => self.see(call, tab, text, *gone).await?,
            Step::Goto(url) => {
                let url = (*url).to_owned();
                self.goto(GotoParams { tab: to, url }, call).await?;
            }
            Step::Picture => {
                let p = ShotParams {
                    tab: to,
                    out: None,
                    full_page: None,
                };
                return Ok(self.screenshot(p, call).await?.get("path").cloned());
            }
        }
        Ok(None)
    }

    pub(super) async fn do_steps(&self, p: DoParams, call: &Call) -> Result<Value, CaptainError> {
        // All of them first: a step that can't be read must not stop the work half done.
        let mut steps = Vec::new();
        for s in &p.steps {
            let step = parse(s).ok_or_else(|| {
                err(
                    ErrorCode::Validation,
                    format!("can't read the step \"{s}\""),
                )
                .with_hint(HOW)
            })?;
            steps.push((s, step));
        }
        let s = self.tab_session(call, &p.tab).await?;
        let there: HashSet<String> = s.tabs().into_iter().map(|t| t.id).collect();
        let mut pictures = Vec::new();
        for (i, (said, step)) in steps.iter().enumerate() {
            match self.step(call, &p.tab, step).await {
                Ok(picture) => pictures.extend(picture),
                Err(e) => {
                    let of = steps.len();
                    let text = format!("step {} of {of}, \"{said}\": {}", i + 1, e.body.message);
                    let mut hint = e.body.hint.unwrap_or_else(|| {
                        let done = if i == 0 {
                            ""
                        } else {
                            "the steps before it are done; "
                        };
                        let tab = &p.tab;
                        format!("{done}capi browser snapshot {tab} shows the page as it is now")
                    });
                    if let [new, ..] = opened(&s, &p.tab, &there).as_slice() {
                        hint = format!("the page opened a new tab, {new}: go on there; {hint}");
                    }
                    return Err(err(e.body.code, text).with_hint(hint));
                }
            }
        }
        let (url, title) = s.where_is(&p.tab).await?;
        let mut out = json!({ "url": url, "title": title, "pictures": pictures });
        let new = opened(&s, &p.tab, &there);
        if !new.is_empty() {
            out["opened"] = json!(new);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_read_as_they_are_said() {
        let click = |name, accept| Some(Step::Click { name, accept });
        assert_eq!(parse("click Sign in"), click("Sign in", false));
        assert_eq!(parse("Accept \"Delete\""), click("Delete", true));
        let typed = |field, text| Some(Step::Type { field, text });
        assert_eq!(parse("type Email = a = b"), typed("Email", "a = b"));
        assert_eq!(parse("type \"Email\" ="), typed("Email", ""));
        let (key, shift) = ("Tab", true);
        assert_eq!(parse("press Shift+Tab"), Some(Step::Press { key, shift }));
        assert_eq!(parse("picture"), Some(Step::Picture));
        for bad in ["type Email", "sleep 3", "click", "picture of it"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_text_is_gone_though_another_has_the_word() {
        let page = "Thanks\nYour message is on its way";
        assert!(shows(page, "your  Message", false));
        assert!(!shows(page, "Message", true));
        assert!(shows("LOADING", "Loading", true));
    }

    fn page(all: &[(&str, &str)]) -> Vec<Named> {
        (1..)
            .zip(all)
            .map(|(n, (role, name))| Named {
                n,
                role: (*role).into(),
                name: (*name).into(),
            })
            .collect()
    }

    #[test]
    fn an_element_is_found_by_its_name() {
        let p = page(&[
            ("link", "Save the date"),
            ("button", "SAVE"),
            ("textbox", "Email address"),
            ("button", "Email us"),
            ("button", "Edit"),
            ("button", "Edit"),
            ("clickable", "Order #7"),
            ("link", "Book"),
            ("button", "Book"),
            ("clickable", "Card Pay now"),
            ("button", "Pay now"),
        ]);
        assert_eq!(find(&p, "Save", false), Ok(2));
        assert_eq!(find(&p, "save the", false), Ok(1));
        assert_eq!(find(&p, "Email", true), Ok(3));
        assert_eq!(
            find(&p, "Edit", false),
            Err(Miss::Several(vec![p[4].clone(), p[5].clone()]))
        );
        assert_eq!(find(&p, "Edit #2", false), Ok(6));
        assert_eq!(find(&p, "Edit #3", false), Err(Miss::None));
        assert_eq!(find(&p, "Order #7", false), Ok(7));
        assert_eq!(find(&p, "button Book", false), Ok(9));
        assert_eq!(find(&p, "Pay", false), Ok(11));
        assert_eq!(find(&p, "Delete", false), Err(Miss::None));
    }
}
