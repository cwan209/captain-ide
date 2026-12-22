//! At most four words in a title an agent writes, subtasks included (Luke 12/22). Agents put half
//! the brief in there, and every list, tree and PR shows titles. The person may write what they
//! like, and a title that is already there stays.

use captain_protocol::{CaptainError, ErrorCode, Role};

const MAX_WORDS: usize = 4;

/// Written without spaces between words: Chinese characters and Japanese kana.
const fn is_cjk(c: char) -> bool {
    matches!(
        c,
        '\u{3005}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}'
    )
}

/// Length in half words: a Chinese character is half a word (most words have two), a run of
/// anything else up to a space, a Chinese character or full-width punctuation is one word. Runs
/// without a letter or digit ("-", "&", an emoji) count nothing.
fn half_words(title: &str) -> usize {
    let mut halves = 0;
    let mut in_word = false;
    for c in title.chars() {
        if is_cjk(c) {
            halves += 1;
            in_word = false;
        } else if c.is_alphanumeric() {
            if !in_word {
                halves += 2;
            }
            in_word = true;
        } else if c.is_whitespace() || c >= '\u{3000}' {
            in_word = false;
        }
    }
    halves
}

/// `now` is the title the task has, if it exists: repeating it changes nothing.
pub fn check(by: Role, title: &str, now: Option<&str>) -> Result<(), CaptainError> {
    let halves = half_words(title);
    if by == Role::User || halves <= MAX_WORDS * 2 || now == Some(title) {
        return Ok(());
    }
    Err(CaptainError::new(
        ErrorCode::Validation,
        format!(
            "the title is too long: {} words, at most {MAX_WORDS} (a Chinese character is half a word, so at most {})",
            halves.div_ceil(2),
            MAX_WORDS * 2
        ),
    )
    .with_hint(
        "name only the work, like \"Fix login retries\" or \"修复登录重试\"; the rest goes in the brief",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_words_or_eight_chinese_characters_fit() {
        for ok in [
            "Fix the login page",
            "Fix login - retries & backoff",
            "修复登录页面重试",
            "修复 login 重试逻辑",
            "修复login重试逻辑",
            "登录：加验证码",
            "Don't re-run src/main.rs v2.1",
            "🚀 Ship it",
        ] {
            assert!(check(Role::Captain, ok, None).is_ok(), "{ok}");
        }
        for long in [
            "Fix the login page retries",
            "修复登录页面的重试",
            "修复 login page 重试逻辑",
            "API，login，page，retry，test",
        ] {
            for by in [Role::Captain, Role::Leader, Role::Worker, Role::External] {
                assert!(check(by, long, None).is_err(), "{long}");
            }
        }
    }

    #[test]
    fn the_refusal_says_the_length_and_what_to_do() {
        let e = check(Role::Leader, "修复登录页面的重试", None).unwrap_err();
        assert!(e.body.message.contains("5 words, at most 4"), "{e:?}");
        assert!(e.body.message.contains("at most 8"), "{e:?}");
        assert!(e.body.hint.unwrap().contains("brief"));
    }

    #[test]
    fn the_person_and_titles_already_there_are_left_alone() {
        let long = "Fix the login page retries";
        assert!(check(Role::User, long, None).is_ok());
        assert!(check(Role::Captain, long, Some(long)).is_ok());
        assert!(check(Role::Captain, long, Some("Fix login")).is_err());
    }
}
