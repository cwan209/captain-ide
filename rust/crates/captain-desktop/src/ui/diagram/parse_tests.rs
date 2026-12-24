use super::*;

fn ids(g: &Graph) -> Vec<&str> {
    g.nodes.iter().map(|n| n.id.as_str()).collect()
}

fn pairs(g: &Graph) -> Vec<(&str, &str)> {
    g.edges
        .iter()
        .map(|e| (g.nodes[e.from].id.as_str(), g.nodes[e.to].id.as_str()))
        .collect()
}

#[test]
fn chains_shapes_and_labels() {
    let g = parse(
        "flowchart LR\n  store[(存储层)] --> ring{{一致性哈希}}\n  ring --> server([HTTP 服务]) --> cli>kvctl]\n",
    )
    .unwrap();
    assert_eq!(g.dir, Dir::Right);
    assert_eq!(ids(&g), ["store", "ring", "server", "cli"]);
    assert_eq!(
        pairs(&g),
        [("store", "ring"), ("ring", "server"), ("server", "cli")]
    );
    let shapes: Vec<_> = g.nodes.iter().map(|n| n.shape).collect();
    assert_eq!(
        shapes,
        [Shape::Cylinder, Shape::Hexagon, Shape::Stadium, Shape::Flag]
    );
    assert_eq!(g.nodes[0].label, ["存储层"]);
}

#[test]
fn link_kinds_and_link_labels() {
    let g = parse(
        "graph TD\na -->|yes| b\na -- no --> c\nb -.-> d\nc ==> d\nd --- e\ne -. later .-> f\nf == go ==> g\n",
    )
    .unwrap();
    let got: Vec<_> = g
        .edges
        .iter()
        .map(|e| (e.label.as_deref(), e.stroke, e.arrow))
        .collect();
    assert_eq!(
        got,
        [
            (Some("yes"), Stroke::Solid, true),
            (Some("no"), Stroke::Solid, true),
            (None, Stroke::Dotted, true),
            (None, Stroke::Thick, true),
            (None, Stroke::Solid, false),
            (Some("later"), Stroke::Dotted, true),
            (Some("go"), Stroke::Thick, true),
        ]
    );
}

#[test]
fn ampersands_semicolons_and_compact_links() {
    let g = parse("flowchart TB; a & b-->c; c-->d").unwrap();
    assert_eq!(pairs(&g), [("a", "c"), ("b", "c"), ("c", "d")]);
}

#[test]
fn hyphenated_ids_and_quoted_labels() {
    let g = parse("flowchart TD\nkv-node[\"kvnode (任意节点)\"] --> kv-b[\"a [b]\"]").unwrap();
    assert_eq!(ids(&g), ["kv-node", "kv-b"]);
    assert_eq!(g.nodes[0].label, ["kvnode (任意节点)"]);
    assert_eq!(g.nodes[1].label, ["a [b]"]);
}

#[test]
fn line_breaks_in_labels() {
    let g = parse("flowchart TD\na[\"kvnode<br/>LRU + TTL\"]").unwrap();
    assert_eq!(g.nodes[0].label, ["kvnode", "LRU + TTL"]);
}

#[test]
fn later_mention_with_a_shape_relabels() {
    let g = parse("flowchart TD\na --> b\nb[成员管理]").unwrap();
    assert_eq!(g.nodes[1].label, ["成员管理"]);
    assert_eq!(g.nodes[0].label, ["a"]);
}

#[test]
fn subgraphs_nest_and_assign_first_mention() {
    let g = parse(
        "flowchart TD\nsubgraph node [每个节点]\n  store --> ring\n  subgraph inner\n    srv\n  end\nend\nring --> other\n",
    )
    .unwrap();
    assert_eq!(g.groups.len(), 2);
    assert_eq!(g.groups[0].title, "每个节点");
    assert_eq!(g.groups[1].parent, Some(0));
    let groups: Vec<_> = g.nodes.iter().map(|n| n.group).collect();
    assert_eq!(groups, [Some(0), Some(0), Some(1), None]);
}

#[test]
fn styling_and_comments_are_skipped() {
    let g = parse(
        "%% top\nflowchart TD\nclassDef hot fill:#f00\na:::hot --> b %% trailing\nstyle a fill:#fff\nclick a href \"x\"\n",
    )
    .unwrap();
    assert_eq!(pairs(&g), [("a", "b")]);
}

#[test]
fn what_it_cannot_read_is_an_error() {
    for bad in [
        "",
        "sequenceDiagram\nA->>B: hi",
        "flowchart XY\na",
        "flowchart TD\na --> ",
        "flowchart TD\na ~~ b",
        "flowchart TD\nend",
    ] {
        assert!(parse(bad).is_err(), "{bad:?} parsed");
    }
}

#[test]
fn too_many_nodes_is_an_error() {
    let body = (0..=MAX_NODES)
        .map(|i| format!("n{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(parse(&format!("flowchart TD\n{body}")).is_err());
}

#[test]
fn a_box_says_which_part_of_the_plan_makes_it() {
    let g = parse("flowchart LR\na[Buy] --> b[Hold]:::part1 --> c:::part2 --> d:::hot\nb --> c")
        .unwrap();
    let parts: Vec<Option<u8>> = g.nodes.iter().map(|n| n.part).collect();
    assert_eq!(parts, [None, Some(0), Some(1), None]);
}

#[test]
fn a_long_label_is_broken_into_lines() {
    let label = |text: &str| {
        let g = parse(&format!("flowchart TD\na[{text}]")).unwrap();
        g.nodes[0].label.clone()
    };
    assert_eq!(label("Short one"), ["Short one"]);
    assert_eq!(
        label("Read the whole configuration file before the first request comes in"),
        [
            "Read the whole configuration file",
            "before the first request comes in"
        ]
    );
    let chinese = label(&"字".repeat(40));
    assert_eq!(chinese, ["字".repeat(18), "字".repeat(18), "字".repeat(4)]);
    let path = label(&format!("see {}", "a/".repeat(30)));
    assert!(path.iter().all(|l| l.width() <= WIDEST), "{path:?}");
    assert_eq!(path.concat(), format!("see{}", "a/".repeat(30)));
    assert_eq!(label("one<br><br>two"), ["one", "", "two"]);
}
