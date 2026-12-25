use super::{End, parse};
use crate::ui::diagram::parse::Dir;

/// The tables of the plan Luke read as a block of made-up code (12/25).
pub(in crate::ui::diagram) const SCHOOL: &str = r#"erDiagram
  teachers ||--o{ sessions : "logs in"
  students ||--o{ lessons : ""
  students ||--o{ payments : ""
  teachers {
    int id PK
    text username UK
  }
  sessions {
    text tokenHash PK
    int teacherId FK
    int expiresAt "UTC, 30 days %% later"
  }
  trialRequests["Trial requests"] {
    int id PK
    text status "new | {contacted} | closed"
  }
  students { int id PK }
  lessons {
    int id PK
    int studentId FK,UK
    int seriesId FK "empty: a single lesson" %% later
  }
  payments {
    int id PK
    varchar(20) method
  }
"#;

#[test]
fn reads_tables_fields_keys_and_relations() {
    let erd = parse(SCHOOL).unwrap();
    let names: Vec<&str> = erd.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "teachers",
            "sessions",
            "students",
            "lessons",
            "payments",
            "Trial requests"
        ]
    );
    assert_eq!(erd.tables[1].fields[2].comment, "UTC, 30 days %% later");
    assert_eq!(
        erd.tables[5].fields[1].comment,
        "new | {contacted} | closed"
    );
    assert_eq!(erd.tables[3].fields[1].keys, ["FK", "UK"]);
    assert_eq!(erd.tables[4].fields[1].kind, "varchar(20)");
    assert_eq!(erd.relations.len(), 3);
    let r = &erd.relations[0];
    assert_eq!((r.from, r.to, r.label.as_deref()), (0, 1, Some("logs in")));
    let (one, any) = (
        End {
            many: false,
            maybe_none: false,
        },
        End {
            many: true,
            maybe_none: true,
        },
    );
    assert_eq!((r.from_end, r.to_end), (one, any));
    assert_eq!(erd.relations[1].label, None);
}

#[test]
fn reads_the_other_ways_to_write_it() {
    let erd = parse(
        "erDiagram\ndirection TB\n\"order line\" }|..|| order-head : of\nperson |o--o| person\nuser:::big {\n string *id\n}\n订单 ||--|{ 商品 : 包含",
    )
    .unwrap();
    assert_eq!(erd.dir, Some(Dir::Down));
    let names: Vec<&str> = erd.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        ["order line", "order-head", "person", "user", "订单", "商品"]
    );
    assert!(erd.relations[0].dashed && erd.relations[0].from_end.many);
    assert_eq!((erd.relations[1].from, erd.relations[1].to), (2, 2));
    assert_eq!(erd.tables[3].fields[0].keys, ["PK"]);
    assert_eq!(erd.tables[3].fields[0].name, "id");
}

#[test]
fn what_it_cannot_read_stays_code() {
    for bad in [
        "flowchart LR\na --> b",
        "erDiagram",
        "erDiagram\na {\n int id",
        "erDiagram\na {\n id\n}",
        "erDiagram\na {\n int id SOMETHING\n}",
        "erDiagram\na --> b",
        "erDiagram\na ||--o{ : x",
        "erDiagram\na 一对多 b",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}
