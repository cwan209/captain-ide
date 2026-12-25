use super::*;
use crate::commands::CommandTable;
use captain_protocol::Api;

struct NoFiles;
impl Files for NoFiles {
    fn read_file(&self, path: &str) -> std::io::Result<String> {
        Ok(format!("file:{path}"))
    }
    fn read_stdin(&self) -> std::io::Result<String> {
        Ok("stdin".into())
    }
}

fn parse(line: &str) -> Result<Value, CaptainError> {
    let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
    let (g, rest) = extract_globals(&words, false)?;
    let t = CommandTable::build(Api::get()?)?;
    let hit = t.matches(&rest).ok_or_else(|| usage("no command"))?;
    parse_params(hit.command, &hit.rest, &g, &NoFiles)
}

#[test]
fn positional_nested_and_numbers() {
    assert_eq!(
        parse("task set t_1 --intent verify --expect-version 3").unwrap(),
        json!({"patch": {"intent": "verify"}, "expectVersion": 3, "id": "t_1"})
    );
    assert_eq!(
        parse("task new Title --parent t_9 --brief-file b.md").unwrap(),
        json!({"parentId": "t_9", "brief": "file:b.md", "title": "Title"})
    );
}

#[test]
fn a_list_in_the_last_place_takes_the_words_that_are_left() {
    let words = ["browser", "do", "b_1a2b", "click Save", "see Saved"].map(str::to_owned);
    let t = CommandTable::build(Api::get().unwrap()).unwrap();
    let hit = t.matches(&words).unwrap();
    assert_eq!(
        parse_params(hit.command, &hit.rest, &GlobalOpts::default(), &NoFiles).unwrap(),
        json!({"tab": "b_1a2b", "steps": ["click Save", "see Saved"]})
    );
}

#[test]
fn a_stray_word_names_the_option_it_belongs_to() {
    let hint = |line: &str| parse(line).unwrap_err().body.hint.unwrap();
    assert!(hint("ask answer a_1 red").ends_with("option: --text"));
    assert!(hint("code tree t_1").contains("--task-id"));
    assert!(!hint("task new a b").contains("option:"));
}

#[test]
fn a_dash_is_read_only_where_a_file_is_meant() {
    let e = parse("task new T --brief -").unwrap_err();
    assert!(e.body.hint.unwrap().contains("--brief-file -"));
    assert!(parse("task new T --brief-file -").is_ok());
    assert!(parse("task new -").is_ok());
}

#[test]
fn a_param_given_twice_differently_is_refused() {
    let e = parse("comment add t_root --task-id t_child --field node --body hi").unwrap_err();
    assert!(e.to_string().contains("given twice"), "{e}");
    // The same value twice is harmless.
    assert!(parse("comment add t_root --task-id t_root --field node --body hi").is_ok());
    assert!(parse("task new T --brief a --brief b").is_err());
    let both = parse("task new T --acceptance a --acceptance b").unwrap();
    assert_eq!(both["acceptance"], "a\nb");
}

#[test]
fn wait_shorthand_and_durations() {
    assert_eq!(
        parse("wait --any r_42ab:idle,exited a_13ef:answered --timeout 90s").unwrap(),
        json!({"any": [
                {"kind": "run", "id": "r_42ab", "states": ["idle", "exited"]},
                {"kind": "ask", "id": "a_13ef", "states": ["answered"]}
            ], "timeoutMs": 90000})
    );
    // Trials (M5): `capi wait --any tr_4c1d:done`.
    assert_eq!(
        wait_condition("tr_4c1d:done,stopped").unwrap(),
        json!({"kind": "trial", "id": "tr_4c1d", "states": ["done", "stopped"]})
    );
    assert!(wait_condition("x_1:done").is_err());
    assert_eq!(
        parse("wait --any tr_4c1d:done").unwrap(),
        json!({"any": [{"kind": "trial", "id": "tr_4c1d", "states": ["done"]}]})
    );
    // §21.3: `--variants` is an array; one comma-joined item is fine, the daemon splits it.
    let v = parse("trial start t_9c1d --variants opus:high,sonnet:medium --budget-usd 6").unwrap();
    assert_eq!(v["taskId"], json!("t_9c1d"));
    assert_eq!(v["budgetUsd"], json!(6));
    let vs: Vec<String> = v["variants"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .flat_map(|x| x.split(',').map(str::to_owned).collect::<Vec<_>>())
        .collect();
    assert_eq!(vs, ["opus:high", "sonnet:medium"]);
    assert_eq!(parse_duration("250ms", "-").unwrap(), 250);
    assert_eq!(parse_duration("1.5s", "-").unwrap(), 1500);
    assert!(parse_duration("5 minutes", "-").is_err());
}

#[test]
fn unknown_flags_and_extra_words_are_usage_errors() {
    let e = parse("task set t_1 --bogus 1").unwrap_err();
    assert_eq!(e.code(), ErrorCode::Usage);
    let e = parse("task get a b").unwrap_err();
    assert!(e.body.message.contains("unexpected argument"));
    let e = parse("task set t_1 --intnt done").unwrap_err();
    assert!(e.body.hint.unwrap().contains("--intent"));
}

#[test]
fn json_object_flag_merges_with_nested_flags() {
    assert_eq!(
        parse("task set t_1 --title A --patch {\"brief\":\"b\"}").unwrap(),
        json!({"patch": {"title": "A", "brief": "b"}, "id": "t_1"})
    );
}

#[test]
fn globals_anywhere() {
    let words: Vec<String> = "--json task tree --fields a,b --yes"
        .split(' ')
        .map(str::to_owned)
        .collect();
    let (g, rest) = extract_globals(&words, false).unwrap();
    assert!(g.json && g.yes);
    assert_eq!(g.fields.unwrap(), vec!["a", "b"]);
    assert_eq!(rest, vec!["task", "tree"]);
}
