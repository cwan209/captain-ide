use super::super::super::actions::tests::tree;
use super::super::super::data::Dep;
use super::*;

#[test]
fn rows_are_numbered_like_plan_md_with_waits_and_lines() {
    let mut d = tree();
    d.nodes[2].acceptance = "- 返回 200\n\n- 有测试".into();
    d.nodes[3].model = Some("sonnet".into());
    d.nodes[0].effort = Some("high".into());
    d.default_model = Some("haiku".into());
    d.deps = vec![Dep {
        blocker_id: "t_0002".into(),
        blocked_id: "t_0004".into(),
    }];
    let r = rows(&d);
    let shown: Vec<(&str, &str, usize)> = r
        .iter()
        .map(|r| (r.number.as_str(), r.title.as_str(), r.depth))
        .collect();
    assert_eq!(
        shown,
        [("1", "后端", 0), ("1.1", "接口", 1), ("2", "前端", 0)]
    );
    assert!(!r[0].leaf && r[1].leaf);
    assert_eq!(r[1].lines.len(), 2);
    assert_eq!(r[1].lines[1].text, "有测试");
    assert_eq!(
        r[2].model,
        Cell {
            text: "sonnet".into(),
            own: true
        }
    );
    assert_eq!(r[1].model.text, "haiku（默认）");
    assert_eq!(r[1].effort.text, "high（继承）");
    assert!(!r[2].ready);
    assert_eq!(r[2].after.len(), 1);
    assert_eq!(
        (r[2].after[0].number.as_str(), r[2].after[0].title.as_str()),
        ("1", "后端")
    );
}

#[test]
fn a_task_names_the_group_it_waits_with() {
    let mut d = tree();
    d.deps = vec![Dep {
        blocker_id: "t_0004".into(),
        blocked_id: "t_0002".into(),
    }];
    let r = rows(&d);
    let with = |r: &TaskRow| r.with.as_ref().map(|g| g.number.clone());
    assert_eq!(
        r.iter().map(with).collect::<Vec<_>>(),
        [None, Some("1".into()), None]
    );
    // Its own wait says more.
    d.deps.push(Dep {
        blocker_id: "t_0004".into(),
        blocked_id: "t_0003".into(),
    });
    assert_eq!(rows(&d)[1].with, None);
}

#[test]
fn archived_rows_drop_out() {
    let mut d = tree();
    d.nodes[1].archived_at = Some("2026-12-21T00:00:00Z".into());
    let r = rows(&d);
    // Its child is still live but has no live parent row to sit under.
    assert_eq!(
        r.iter().map(|r| r.number.as_str()).collect::<Vec<_>>(),
        ["1"]
    );
    assert_eq!(r[0].title, "前端");
}

#[test]
fn lines_keep_their_markers_and_renumber() {
    let l = lines("1. 先跑测试\n2) 再看截图\n  - [ ] 缩进\n无标记");
    let p: Vec<(&str, &str)> = l
        .iter()
        .map(|l| (l.prefix.as_str(), l.text.as_str()))
        .collect();
    assert_eq!(
        p,
        [
            ("1. ", "先跑测试"),
            ("2) ", "再看截图"),
            ("  - [ ] ", "缩进"),
            ("", "无标记")
        ]
    );
    assert_eq!(join(&l[1..2]), "1) 再看截图");
    assert_eq!(join(&l), "1. 先跑测试\n2) 再看截图\n  - [ ] 缩进\n无标记");
    let ten = lines(
        &(1..=10)
            .map(|i| format!("{i}. x"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    assert_eq!(join(&ten[9..]), "1. x");
}

#[test]
fn the_page_keeps_plan_md_up_to_the_tasks() {
    use super::super::super::data::{Field, PlanDoc, Section};
    let sec = |task: &str, line: usize| Section {
        task_id: task.into(),
        field: Field::Title,
        line,
        col: 0,
    };
    let mut doc = PlanDoc {
        markdown: "# 根\n\n## Plan\n\n正文\n\n## Tasks\n\n### 1 后端\n".into(),
        sections: vec![sec("t_r", 0), sec("t_a", 8)],
        ..PlanDoc::default()
    };
    prose_only(&mut doc, "t_r");
    assert_eq!(doc.markdown, "# 根\n\n## Plan\n\n正文\n");
    assert_eq!(doc.sections.len(), 1);
    // No subtasks: nothing to cut.
    let mut alone = PlanDoc {
        markdown: "# 根\n".into(),
        sections: vec![sec("t_r", 0)],
        ..PlanDoc::default()
    };
    prose_only(&mut alone, "t_r");
    assert_eq!(alone.markdown, "# 根\n");
}

#[test]
fn an_edit_keeps_the_numbers_of_each_list() {
    // Under a heading the first point became "2." with any edit (exploratory test 12/23).
    for text in [
        "必须：\n1. 一\n2. 二",
        "1. 一\n  - 细节\n2. 二",
        "1. 一\n  1. 甲\n  2. 乙\n2. 二\n  1. 丙",
        "接口：\n1. 一\n2. 二\n界面：\n1. 三",
    ] {
        assert_eq!(join(&lines(text)), text);
    }
    let mut all = lines("1. 一\n2. 二");
    all.extend(lines("1. 三"));
    assert_eq!(join(&all), "1. 一\n2. 二\n3. 三");
    all.remove(0);
    assert_eq!(join(&all), "1. 二\n2. 三");
}
