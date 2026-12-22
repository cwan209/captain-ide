//! Which jq programs only reshape what they are given. jq can also load modules and files and read
//! the environment, so a program may name fields, variables and the functions listed here; any
//! other word goes to the person. `gh --jq` runs the same language.

const FUNCTIONS: &str = " true false null not and or as if then elif else end reduce foreach try \
    catch select map length keys keys_unsorted values has in contains inside any all add first \
    last nth range limit until while repeat recurse walk flatten reverse sort sort_by group_by \
    unique unique_by min max min_by max_by to_entries from_entries with_entries type nulls \
    booleans numbers strings arrays objects iterables scalars empty error tostring tonumber tojson \
    fromjson split join test match capture scan sub gsub splits ascii_downcase ascii_upcase \
    startswith endswith ltrimstr rtrimstr trim ltrim rtrim explode implode index rindex indices \
    floor ceil round sqrt fabs paths path getpath leaf_paths del delpaths to_number pick now \
    todate fromdate strftime strptime mktime gmtime fromdateiso8601 todateiso8601 transpose ";

/// What the reader is inside of.
#[derive(Clone, Copy, PartialEq, Eq)]
enum In {
    Object,
    If,
    Text,
    Other,
}

/// Whether `program` only reshapes its input.
pub(super) fn only_reshapes(program: &str) -> bool {
    let mut inside: Vec<In> = Vec::new();
    // The last sign before the place read, spaces left out.
    let mut before = ' ';
    let mut rest = program;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        if inside.last() == Some(&In::Text) {
            match c {
                '"' => {
                    inside.pop();
                    before = '"';
                }
                '\\' => {
                    let Some(e) = rest.chars().next() else {
                        return false;
                    };
                    rest = &rest[e.len_utf8()..];
                    if e == '(' {
                        inside.push(In::Other);
                        before = '(';
                    }
                }
                _ => {}
            }
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let n = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let word = &program[program.len() - rest.len() - 1..][..=n];
            rest = &rest[n..];
            // `{name, size}` is short for `{name: .name, size: .size}`.
            let key = inside.last() == Some(&In::Object) && matches!(before, '{' | ',');
            if !key && !FUNCTIONS.split_whitespace().any(|f| f == word) {
                return false;
            }
            match word {
                "if" if !key => inside.push(In::If),
                "end" if !key && inside.pop() != Some(In::If) => return false,
                _ => {}
            }
            before = 'a';
            continue;
        }
        match c {
            '.' | '$' | '@' => {
                let n = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                let word = &rest[..n];
                if c == '$' && (word.is_empty() || word == "ENV" || word.starts_with("__")) {
                    return false;
                }
                rest = &rest[n..];
            }
            '"' => inside.push(In::Text),
            '{' => inside.push(In::Object),
            '(' | '[' => inside.push(In::Other),
            '}' if inside.pop() != Some(In::Object) => return false,
            ')' | ']' if inside.pop() != Some(In::Other) => return false,
            '}' | ')' | ']' => {}
            ' ' | '\t' | '\n' => continue,
            c if c.is_ascii_digit() || "|,:;=<>+-*/%?!".contains(c) => {}
            _ => return false,
        }
        before = c;
    }
    inside.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_that_reshape() {
        for p in [
            ".",
            ".[].title",
            ".items | length",
            ".files[] | select(.additions > 3) | .path",
            "{name, id: .node.id, \"n\": 1}",
            ".[] | \"\\(.number) \\(.title | ascii_downcase) by env\"",
            "map({key: .a, value: (.b // \"-\")}) | from_entries",
            ".spec.env, .",
            "if .a then {x: 1, y} else [.b, 2.5] end",
            ".[0] as $first | $first.name",
            "[.[] | @base64]",
            "to_entries[] | select(.key | test(\"^a\"; \"i\"))",
        ] {
            assert!(only_reshapes(p), "{p}");
        }
    }

    #[test]
    fn programs_that_reach_further_or_are_not_known() {
        for p in [
            "env",
            "env.HOME",
            "$ENV",
            "$ENV.HOME",
            "$__prog_args",
            "$ __loc__",
            "\"\\(env)\"",
            "\"\\($ENV.A)\"",
            "\"\\(\"\\(env)\")\"",
            "[1, env, 2]",
            "{a: env}",
            "{a: 1 | env}",
            "{(env.A): 1}",
            "{a: if true then 1, env else 2 end}",
            "{a: [1, env]}",
            "import \"a\" as a; .",
            "import \"a\" as $a; $a",
            "include \"a\"; .",
            "\"a\" | modulemeta",
            "input_filename",
            "get_search_list",
            "a::b",
            "def f: env; f",
            ". # \"\nenv",
            "\"unclosed",
            "(.a",
            ".a)",
            "\"\\",
        ] {
            assert!(!only_reshapes(p), "{p}");
        }
    }
}
