use super::{STUB, layout};
use crate::ui::diagram::erd::parse;
use crate::ui::diagram::erd::tests::SCHOOL;
use crate::ui::diagram::layout::Rect;
use crate::ui::diagram::parse::Dir;

fn apart(a: &Rect, b: &Rect) -> bool {
    a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y
}

#[test]
fn tables_stand_apart_and_lines_meet_their_borders() {
    let erd = parse(&format!("{SCHOOL}\nlessons |o--o{{ lessons : repeats")).unwrap();
    let sizes: Vec<(f32, f32)> = erd
        .tables
        .iter()
        .map(|t| (160., 26. + 20. * t.fields.iter().map(|_| 1.).sum::<f32>()))
        .collect();
    let labels: Vec<Option<(f32, f32)>> = erd
        .relations
        .iter()
        .map(|r| r.label.as_ref().map(|_| (50., 16.)))
        .collect();
    for dir in [Dir::Right, Dir::Left, Dir::Down, Dir::Up] {
        let p = layout(&erd, dir, &sizes, &labels);
        for (i, a) in p.nodes.iter().enumerate() {
            assert!((a.w, a.h) == sizes[i], "{dir:?} {i}");
            assert!(a.x >= 0. && a.y >= 0. && a.right() <= p.width && a.bottom() <= p.height);
            assert!(p.nodes[i + 1..].iter().all(|b| apart(a, b)), "{dir:?} {i}");
        }
        for (r, route) in erd.relations.iter().zip(&p.routes) {
            for (table, tip, next) in [
                (r.from, route[0], route[1]),
                (r.to, route[route.len() - 1], route[route.len() - 2]),
            ] {
                let b = p.nodes[table];
                let on_side = (tip.0 - b.x).abs() < 0.1 || (tip.0 - b.right()).abs() < 0.1;
                let on_end = (tip.1 - b.y).abs() < 0.1 || (tip.1 - b.bottom()).abs() < 0.1;
                assert!(on_side || on_end, "{dir:?} {tip:?} {b:?}");
                let straight = (tip.0 - next.0).hypot(tip.1 - next.1);
                assert!(
                    straight >= STUB - 0.1,
                    "{dir:?}: room for the foot, {straight}"
                );
            }
        }
    }
}

#[test]
fn tables_without_relations_fill_rows() {
    let names: Vec<String> = (0..6).map(|i| format!("t{i}")).collect();
    let erd = parse(&format!("erDiagram\n{}", names.join("\n"))).unwrap();
    let p = layout(&erd, Dir::Right, &[(200., 100.); 6], &[]);
    let tops: Vec<f32> = p.nodes.iter().map(|r| r.y).collect();
    assert!(
        (tops[0] - tops[2]).abs() < 0.1 && tops[3] > tops[2],
        "{tops:?}"
    );
    assert!(p.width <= 712.);
}

/// The six tables of Luke's website: in one column they were 1.5 screens high, both sides empty.
#[test]
fn islands_stand_beside_each_other() {
    let erd = parse(
        "erDiagram\nteachers ||--o{ sessions : \"\"\nstudents ||--o{ lessons : \"\"\nstudents ||--o{ payments : \"\"\ntrialRequests",
    )
    .unwrap();
    let rows = |t: &str| match t {
        "sessions" => 3.,
        "teachers" => 4.,
        "students" => 7.,
        "payments" => 8.,
        _ => 9.,
    };
    let sizes: Vec<(f32, f32)> = (erd.tables.iter())
        .map(|t| (180., 28. + 20. * rows(&t.name)))
        .collect();
    let p = layout(&erd, Dir::Right, &sizes, &[None; 3]);
    assert!(
        p.width <= 712. && p.height < 560.,
        "{} {}",
        p.width,
        p.height
    );
    for (i, a) in p.nodes.iter().enumerate() {
        assert!(p.nodes[i + 1..].iter().all(|b| apart(a, b)), "{i}");
    }
    // A narrow panel takes them one below the other rather than smaller.
    assert!(layout(&erd, Dir::Down, &sizes, &[None; 3]).width <= 460.);
}
