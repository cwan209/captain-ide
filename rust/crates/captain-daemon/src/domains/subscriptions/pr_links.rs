//! PR auto-attach (§12, #105): which PRs a task's agent named, and which branch is a task's.

/// `https://github.com/o/r/pull/12` and friends in free text → (`o/r#12`, url), first URL per PR
/// kept in order of first appearance, last URL wins (as TS's Map did).
#[must_use]
pub fn prs_in(text: &str) -> Vec<(String, String)> {
    const PREFIX: &str = "https://github.com/";
    let mut out: Vec<(String, String)> = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(PREFIX) {
        let tail = &rest[at + PREFIX.len()..];
        rest = &rest[at + PREFIX.len()..];
        let name = |s: &str| {
            s.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.' || c == '-'))
                .unwrap_or(s.len())
        };
        let o = name(tail);
        if o == 0 || !tail[o..].starts_with('/') {
            continue;
        }
        let after_owner = &tail[o + 1..];
        let r = name(after_owner);
        if r == 0 || !after_owner[r..].starts_with("/pull/") {
            continue;
        }
        let digits = &after_owner[r + "/pull/".len()..];
        let n = digits
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(digits.len());
        if n == 0 {
            continue;
        }
        let key = format!("{}/{}#{}", &tail[..o], &after_owner[..r], &digits[..n]);
        let url_len = PREFIX.len() + o + 1 + r + "/pull/".len() + n;
        let url = text[text.len() - rest.len() - PREFIX.len()..][..url_len].to_owned();
        if let Some(e) = out.iter_mut().find(|(k, _)| *k == key) {
            e.1 = url;
        } else {
            out.push((key, url));
        }
    }
    out
}

/// `captain/t_<32 hex>` → the task id.
#[must_use]
pub fn task_of_branch(head: &str) -> Option<&str> {
    let id = head.strip_prefix("captain/")?;
    let hex = id.strip_prefix("t_")?;
    (hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_pr_urls_in_free_text() {
        let t = "Opened https://github.com/acme/app/pull/12 (see https://github.com/acme/app/pull/12/files) \
                 and https://github.com/x.y/z-1/pull/3. Not https://github.com/acme/app/issues/4 \
                 nor https://github.com/acme/pull/5.";
        assert_eq!(
            prs_in(t),
            vec![
                (
                    "acme/app#12".into(),
                    "https://github.com/acme/app/pull/12".into()
                ),
                (
                    "x.y/z-1#3".into(),
                    "https://github.com/x.y/z-1/pull/3".into()
                ),
            ]
        );
        assert!(prs_in("nothing").is_empty());
    }

    #[test]
    fn task_branches() {
        let id = format!("t_{}", "a".repeat(32));
        assert_eq!(task_of_branch(&format!("captain/{id}")), Some(id.as_str()));
        assert_eq!(task_of_branch("captain/t_123"), None);
        assert_eq!(task_of_branch("feature/x"), None);
    }
}
