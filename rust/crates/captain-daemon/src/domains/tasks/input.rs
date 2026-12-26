//! What a task may be given (exploratory testing 12/22): a title someone can read, a model and an
//! effort Claude can start on, and a brief that fits its command line. Refused when it is set, so
//! the caller hears it, not the person an hour later on a failed run.

use captain_adapters::claude_code::models::{EFFORTS, misspelled};
use captain_core::domains::tasks::{MergeParams, SplitParams, UpdateParams};
use captain_core::{Task, TaskCreateParams};
use captain_protocol::{CaptainError, ErrorCode, Role};

use super::title_length;

/// Brief and acceptance criteria together, in bytes. They reach Claude as one argument with
/// Captain's own words around them, and Linux allows 128 KB for one argument.
const MAX_BRIEF: usize = 100_000;

fn validation(msg: impl Into<String>, hint: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Validation, msg).with_hint(hint)
}

pub fn check_model(model: &str) -> Result<(), CaptainError> {
    let hint = "for example: haiku, sonnet, opus, or a full model name; for Codex, codex or a gpt- name; for Gemini, gemini or a gemini- name";
    if model.is_empty() || model.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(validation("a model is one word, its name alone", hint));
    }
    match misspelled(model) {
        Some(meant) => Err(validation(
            format!("there is no model \"{model}\"; did you mean {meant}?"),
            hint,
        )),
        None => Ok(()),
    }
}

pub fn check_effort(effort: &str) -> Result<(), CaptainError> {
    if EFFORTS.contains(&effort) {
        return Ok(());
    }
    Err(validation(
        format!("there is no effort \"{}\"", effort.escape_debug()),
        format!("one of: {}", EFFORTS.join(", ")),
    ))
}

pub fn check_models<'a>(models: impl IntoIterator<Item = &'a str>) -> Result<(), CaptainError> {
    models.into_iter().try_for_each(check_model)
}

/// Shows nothing on a screen, though it is not whitespace: zero-width and direction marks, soft
/// hyphens, fillers, variation selectors and tags.
const fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{ffa0}' | '\u{e0000}'..='\u{e0fff}'
    )
}

/// A title is one line that every list and terminal prints: line breaks become spaces, terminal
/// colours and other control characters go.
fn clean_title(title: &str) -> Result<String, CaptainError> {
    let mut out = String::with_capacity(title.len());
    let mut chars = title.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.next_if_eq(&'[').is_some() {
            // The rest of a colour code would stay behind as "[31m".
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        } else if c.is_whitespace() {
            out.push(if c.is_control() { ' ' } else { c });
        } else if !c.is_control() {
            out.push(c);
        }
    }
    let out = out.trim();
    if out.chars().all(|c| c.is_whitespace() || invisible(c)) {
        return Err(validation(
            "a task needs a title",
            "say in a few words what it is about",
        ));
    }
    Ok(out.to_owned())
}

fn check_brief(brief: &str, acceptance: &str) -> Result<(), CaptainError> {
    let size = brief.len() + acceptance.len();
    if size <= MAX_BRIEF {
        return Ok(());
    }
    Err(validation(
        format!(
            "the brief and acceptance criteria are too long to start an agent with: {} KB, at most {} KB",
            size.div_ceil(1000),
            MAX_BRIEF / 1000
        ),
        "put the long part in a file the agent can read, and name that file in the brief",
    ))
}

pub fn new_task(p: &mut TaskCreateParams, by: Role) -> Result<(), CaptainError> {
    p.title = clean_title(&p.title)?;
    title_length::check(by, &p.title, None)?;
    p.model.as_deref().map_or(Ok(()), check_model)?;
    p.effort.as_deref().map_or(Ok(()), check_effort)?;
    check_brief(
        p.brief.as_deref().unwrap_or_default(),
        p.acceptance.as_deref().unwrap_or_default(),
    )
}

/// Only what the call changes: an older task with a bad value can still be edited.
pub fn changed_task(
    p: &mut UpdateParams,
    by: Role,
    now: impl Fn() -> Result<Task, CaptainError>,
) -> Result<(), CaptainError> {
    let patch = &mut p.patch;
    if let Some(title) = &mut patch.title {
        *title = clean_title(title)?;
        if by != Role::User {
            title_length::check(by, title, Some(&now()?.title))?;
        }
    }
    if let Some(Some(model)) = &patch.model {
        check_model(model)?;
    }
    if let Some(Some(effort)) = &patch.effort {
        check_effort(effort)?;
    }
    if patch.brief.is_none() && patch.acceptance.is_none() {
        return Ok(());
    }
    let now = now()?;
    check_brief(
        patch.brief.as_deref().unwrap_or(&now.brief),
        patch.acceptance.as_deref().unwrap_or(&now.acceptance),
    )
}

pub fn split_off(p: &mut SplitParams, by: Role) -> Result<(), CaptainError> {
    p.title = clean_title(&p.title)?;
    title_length::check(by, &p.title, None)?;
    p.model.as_deref().map_or(Ok(()), check_model)?;
    p.effort.as_deref().map_or(Ok(()), check_effort)?;
    check_brief(&p.brief, "")?;
    check_brief(p.left.as_deref().unwrap_or_default(), "")
}

/// `gone` goes into `into`: one agent has to start with both.
pub fn merged(p: &mut MergeParams, by: Role, gone: &Task, into: &Task) -> Result<(), CaptainError> {
    if let Some(title) = &mut p.title {
        *title = clean_title(title)?;
        title_length::check(by, title, Some(&into.title))?;
    }
    check_brief(
        &format!("{}{}", gone.brief, into.brief),
        &format!("{}{}", gone.acceptance, into.acceptance),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_one_readable_line() {
        let ok = |t: &str| clean_title(t).unwrap();
        assert_eq!(ok("  修 登录\n第二行\t完 "), "修 登录 第二行 完");
        assert_eq!(ok("\u{1b}[31mred\u{1b}[0m\u{7} alert"), "red alert");
        assert_eq!(ok("a\u{1b}]b"), "a]b");
        assert_eq!(ok("👩\u{200d}💻 pair"), "👩\u{200d}💻 pair");
        for empty in [
            "",
            "   ",
            "\t\n",
            "\u{200b}\u{feff}",
            "\u{1b}[31m",
            "\u{3000}",
        ] {
            let e = clean_title(empty).unwrap_err();
            assert_eq!(e.body.message, "a task needs a title", "{empty:?}");
        }
    }

    #[test]
    fn a_wrong_model_or_effort_says_what_is_right() {
        let msg = |r: Result<(), CaptainError>| r.unwrap_err().body;
        assert_eq!(
            msg(check_model("sonet")).message,
            "there is no model \"sonet\"; did you mean sonnet?"
        );
        assert!(check_model("").is_err() && check_model("use opus").is_err());
        assert!(check_models(["opus", "gpt-9"]).is_ok());
        let e = msg(check_effort("banana"));
        assert_eq!(e.message, "there is no effort \"banana\"");
        assert_eq!(e.hint.unwrap(), "one of: low, medium, high, xhigh, max");
    }
}
