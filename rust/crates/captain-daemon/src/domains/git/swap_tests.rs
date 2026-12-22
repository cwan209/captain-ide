use super::*;

struct World {
    dir: tempfile::TempDir,
}

impl World {
    /// `m`, `d/gone` and `place` are there; `m`, `place/a` and `n/new` are to come.
    fn new() -> (Self, Swap) {
        let w = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        for (f, text) in [
            ("repo/m", "old"),
            ("repo/d/gone", "old"),
            ("repo/place", "old"),
            ("stage/new/m", "new"),
            ("stage/new/place/a", "new"),
            ("stage/new/n/new", "new"),
        ] {
            let p = w.dir.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let how = [
            ("m", 'M'),
            ("d/gone", 'D'),
            ("place", 'D'),
            ("place/a", 'A'),
            ("n/new", 'A'),
        ];
        let mut swap = Swap::look(
            &w.dir.path().join("repo"),
            &w.dir.path().join("stage"),
            how.into_iter().map(|(f, h)| (f.to_owned(), h)),
        );
        assert!(Swap::possible(&swap.repo, &swap.stage));
        assert!(swap.staged());
        swap.save().unwrap();
        let swap = Swap::saved(&swap.stage).unwrap();
        (w, swap)
    }

    fn write(&self, f: &str, text: &str) {
        std::fs::write(self.dir.path().join("repo").join(f), text).unwrap();
    }

    /// Every file below the checkout, with its text.
    fn files(&self) -> String {
        fn walk(dir: &Path, root: &Path, all: &mut Vec<String>) {
            let entries: Vec<_> = std::fs::read_dir(dir).unwrap().collect();
            if entries.is_empty() {
                all.push(format!("{}/", dir.strip_prefix(root).unwrap().display()));
            }
            for e in entries {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, root, all);
                } else {
                    let name = p.strip_prefix(root).unwrap().display();
                    all.push(format!("{name}={}", std::fs::read_to_string(&p).unwrap()));
                }
            }
        }
        let root = self.dir.path().join("repo");
        let mut all = Vec::new();
        walk(&root, &root, &mut all);
        all.sort();
        all.join(" ")
    }
}

const OLD: &str = "d/gone=old m=old place=old";
const NEW: &str = "m=new n/new=new place/a=new";

#[tokio::test]
async fn puts_the_new_files_in_and_takes_them_back() {
    let (w, swap) = World::new();
    assert_eq!(swap.put_in().await.unwrap(), None);
    assert_eq!(w.files(), NEW);
    assert_eq!(swap.take_back().await.unwrap(), Vec::<String>::new());
    assert_eq!(w.files(), OLD);
    // Cut off itself and done again.
    assert_eq!(swap.take_back().await.unwrap(), Vec::<String>::new());
    assert_eq!(w.files(), OLD);
}

#[tokio::test]
async fn a_file_saved_before_its_turn_stops_it_and_stays() {
    for (f, text) in [
        ("m", "mine"),
        ("d/gone", "mine"),
        ("place", "mine"),
        // The same length, within the same second.
        ("m", "OLD"),
    ] {
        let (w, swap) = World::new();
        w.write(f, text);
        assert_eq!(swap.put_in().await.unwrap(), Some(f.to_owned()));
        assert_eq!(swap.take_back().await.unwrap(), vec![f.to_owned()]);
        assert_eq!(
            w.files(),
            OLD.replace(&format!("{f}=old"), &format!("{f}={text}"))
        );
    }
}

#[tokio::test]
async fn a_new_file_of_the_persons_with_a_name_the_work_adds_stays() {
    let (w, swap) = World::new();
    std::fs::create_dir(w.dir.path().join("repo/n")).unwrap();
    w.write("n/new", "mine");
    assert_eq!(swap.put_in().await.unwrap(), Some("n/new".into()));
    assert_eq!(swap.take_back().await.unwrap(), vec!["n/new".to_owned()]);
    assert_eq!(w.files(), "d/gone=old m=old n/new=mine place=old");
}

#[tokio::test]
async fn what_is_saved_over_a_new_file_is_not_taken_back() {
    let (w, swap) = World::new();
    assert_eq!(swap.put_in().await.unwrap(), None);
    w.write("m", "mine");
    assert_eq!(swap.take_back().await.unwrap(), vec!["m".to_owned()]);
    assert_eq!(w.files(), "d/gone=old m=mine place=old");
}

/// An editor that writes in place had the file open when it was moved.
#[tokio::test]
async fn a_late_write_to_an_old_file_is_kept() {
    use std::io::Write as _;
    let (w, swap) = World::new();
    let m = w.dir.path().join("repo/m");
    let mut open = std::fs::OpenOptions::new().append(true).open(m).unwrap();
    assert!(swap.put_one(&swap.entries[0]).unwrap());
    open.write_all(b" and mine").unwrap();
    assert_eq!(swap.take_back().await.unwrap(), vec!["m".to_owned()]);
    assert_eq!(w.files(), "d/gone=old m=old and mine place=old");
}

#[tokio::test]
async fn a_daemon_killed_between_two_steps_loses_nothing() {
    let (w, swap) = World::new();
    let m = &swap.entries[0];
    assert!(
        take(
            &swap.repo.join("m"),
            &swap.at("old", m),
            m.old.as_ref().unwrap()
        )
        .unwrap()
    );
    assert_eq!(w.files(), "d/gone=old place=old");
    assert_eq!(swap.take_back().await.unwrap(), Vec::<String>::new());
    assert_eq!(w.files(), OLD);
}

#[tokio::test]
async fn nothing_is_written_through_a_link_or_moved_when_the_new_files_do_not_fit() {
    let (w, swap) = World::new();
    let other = w.dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    std::os::unix::fs::symlink(&other, w.dir.path().join("repo/n")).unwrap();
    assert_eq!(swap.put_in().await.unwrap(), Some("n/new".into()));
    assert!(std::fs::read_dir(&other).unwrap().next().is_none());

    let (_w, mut swap) = World::new();
    std::fs::remove_file(swap.stage.join("new/m")).unwrap();
    assert!(!swap.staged());
}
