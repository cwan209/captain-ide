use super::super::layout::Rect;
use super::super::sequence_layout::{Placed, layout};
use super::{Item, Side, parse};

const LOGIN: &str = "sequenceDiagram
    autonumber
    actor U as User
    participant W as Web app<br/>(browser)
    U->>+W: Open the page
    W-->>U: Login form %% comment
    loop every minute
      W->>W: Check the session
      alt still valid
        W->>api-server: Ask for a fresh and rather long token name
      else expired
        Note right of api-server: Back to the login form
      end
    end
    Note over U,W: Done;
    deactivate W";

fn placed(src: &str) -> Placed {
    let seq = parse(src).unwrap();
    layout(&seq, &|l| {
        f32::from(u16::try_from(l.chars().count()).unwrap()) * 7.
    })
}

#[test]
fn reads_people_messages_notes_and_blocks() {
    let s = parse(LOGIN).unwrap();
    let names: Vec<String> = s.people.iter().map(|p| p.join("|")).collect();
    assert_eq!(names, ["User", "Web app|(browser)", "api-server"]);
    assert_eq!(
        s.items[1],
        Item::Message {
            from: 1,
            to: 0,
            text: vec!["2. Login form".into()],
            dotted: true,
            head: true
        }
    );
    assert_eq!(s.items[2], Item::Open("loop every minute".into()));
    assert_eq!(s.items[6], Item::Split("else expired".into()));
    assert!(matches!(
        &s.items[10],
        Item::Note { side: Side::Over, from: 0, to: 1, text } if text[0] == "Done"
    ));
}

#[test]
fn what_it_cannot_read_is_an_error() {
    for bad in [
        "flowchart TD\na --> b",
        "sequenceDiagram",
        "sequenceDiagram\nhello there",
        "sequenceDiagram\nloop x\nA->>B: hi",
        "sequenceDiagram\nA->>B: hi\nend",
        "sequenceDiagram\nNote near A: x",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

fn apart(a: &Rect, b: &Rect) -> bool {
    a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y
}

#[test]
fn nothing_overlaps_or_leaves_the_sheet() {
    let p = placed(LOGIN);
    let texts: Vec<&Rect> = p
        .people
        .iter()
        .chain(p.notes.iter().chain(&p.words).map(|w| &w.at))
        .collect();
    for (i, a) in texts.iter().enumerate() {
        for b in &texts[i + 1..] {
            assert!(apart(a, b), "{a:?} {b:?}");
        }
    }
    for r in texts.iter().copied().chain(&p.frames) {
        assert!(
            r.x >= 0. && r.right() <= p.width && r.bottom() <= p.height,
            "{r:?}"
        );
    }
    // The inner frame closes first and lies inside the outer one, with its `else` line.
    let (inner, outer) = (p.frames[0], p.frames[1]);
    assert!(outer.x < inner.x && inner.right() < outer.right());
    assert!(outer.y < inner.y && inner.bottom() < outer.bottom());
    assert_eq!(p.splits[0].0, inner.x);
    // A message fits between the two it goes between.
    let long = &p
        .words
        .iter()
        .find(|w| w.lines[0].starts_with("4."))
        .unwrap()
        .at;
    let middle = |r: &Rect| r.x + r.w / 2.;
    assert!(middle(&p.people[1]) < long.x && long.right() < middle(&p.people[2]));
}
