//! Pure predicate evaluation for subscriptions (§14.4): every key must hold; `all`/`any` nest.
//! A key is a dotted path into the event (`kind`, `data.repo`); its test is one of `eq`, `in`,
//! `glob` or `exists`. The match object was checked against the protocol schema on the way in.

use serde_json::Value;

/// Dotted path into an event: `kind`, `data.repo`, `data.number`.
#[must_use]
pub fn value_at<'a>(obj: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(obj, |cur, part| cur.as_object()?.get(part))
}

/// `*` matches any run of characters, `?` one; everything else is literal.
#[must_use]
pub fn glob_match(pattern: &str, value: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let v: Vec<char> = value.chars().collect();
    // Iterative wildcard match with backtracking to the last `*`.
    let (mut i, mut j) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while j < v.len() {
        if i < p.len() && (p[i] == '?' || p[i] == v[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if let Some((si, sj)) = star {
            i = si + 1;
            j = sj + 1;
            star = Some((si, sj + 1));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

fn test(t: &Value, v: Option<&Value>) -> bool {
    let Some(t) = t.as_object() else {
        return false;
    };
    if let Some(eq) = t.get("eq") {
        return v == Some(eq);
    }
    if let Some(list) = t.get("in").and_then(Value::as_array) {
        return v.is_some_and(|v| list.contains(v));
    }
    if let Some(g) = t.get("glob").and_then(Value::as_str) {
        return v.and_then(Value::as_str).is_some_and(|s| glob_match(g, s));
    }
    if let Some(e) = t.get("exists").and_then(Value::as_bool) {
        return v.is_some_and(|v| !v.is_null()) == e;
    }
    false
}

#[must_use]
pub fn matches(m: &Value, event: &Value) -> bool {
    let Some(m) = m.as_object() else {
        return false;
    };
    m.iter().all(|(key, spec)| match (key.as_str(), spec) {
        ("all", Value::Array(subs)) => subs.iter().all(|s| matches(s, event)),
        ("any", Value::Array(subs)) => subs.iter().any(|s| matches(s, event)),
        (_, Value::Array(_)) => true,
        (_, spec) => test(spec, value_at(event, key)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn globs() {
        assert!(glob_match("acme/*", "acme/app"));
        assert!(glob_match("a?c", "abc"));
        assert!(glob_match("*", ""));
        assert!(glob_match("a*b*c", "a-x-b-y-c"));
        assert!(!glob_match("a*b", "a-x-c"));
        assert!(!glob_match("a.c", "abc"));
        assert!(glob_match("line1*", "line1\nline2"));
    }

    #[test]
    fn predicates_nest() {
        let e = json!({"kind": "pr.commented", "data": {"repo": "acme/app", "number": 12, "self": false}});
        assert!(matches(&json!({"kind": {"eq": "pr.commented"}}), &e));
        assert!(matches(&json!({"data.number": {"in": [1, 12]}}), &e));
        assert!(!matches(&json!({"data.number": {"eq": "12"}}), &e));
        assert!(matches(
            &json!({"data.repo": {"glob": "acme/*"}, "data.sha": {"exists": false}}),
            &e
        ));
        // The global PR subscription: not the person's own comment.
        let not_self =
            json!({"any": [{"data.self": {"exists": false}}, {"data.self": {"eq": false}}]});
        assert!(matches(&not_self, &e));
        assert!(!matches(&not_self, &json!({"data": {"self": true}})));
        assert!(matches(&not_self, &json!({"data": {}})));
        assert!(!matches(&json!({"all": [{"kind": {"eq": "x"}}]}), &e));
        assert!(matches(&json!({}), &e));
    }
}
