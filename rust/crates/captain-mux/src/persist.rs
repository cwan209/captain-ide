//! Layout persistence: windows, splits, tags and each pane's directory, saved so that a server
//! started after a detach-and-quit, a crash or a reboot can put them back. Programs are not
//! saved: a restored pane runs the login shell in its old directory, and whoever owns a tagged
//! pane (the daemon, a panel) respawns its program through the control surface.

use std::collections::BTreeMap;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::layout::{Node, PaneId};

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub version: u32,
    pub active: usize,
    pub windows: Vec<SavedWindow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub name: String,
    pub tag: Option<String>,
    pub layout: Node,
    pub focus: PaneId,
    pub zoom: bool,
    pub panes: BTreeMap<PaneId, SavedPane>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPane {
    pub tag: Option<String>,
    pub cwd: Option<String>,
    #[serde(default)]
    pub no_split: bool,
}

impl Saved {
    #[must_use]
    pub fn new(active: usize, windows: Vec<SavedWindow>) -> Saved {
        Saved {
            version: VERSION,
            active,
            windows,
        }
    }
}

/// `None` when there is no file, or one we cannot read: a bad state file must never stop the
/// server from starting, it only costs the old layout.
#[must_use]
pub fn load(path: &Path) -> Option<Saved> {
    let text = std::fs::read(path).ok()?;
    let saved: Saved = serde_json::from_slice(&text).ok()?;
    (saved.version == VERSION).then_some(saved)
}

/// Writes through a temporary file and a rename, so a crash mid-write leaves the old layout.
/// The file names directories and tags, so only the owner may read it.
pub fn store(path: &Path, json: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(json.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Split, SplitSize};

    #[test]
    fn round_trips_and_ignores_garbage() {
        let dir = std::env::temp_dir().join(format!("capi-mux-persist-{}", std::process::id()));
        let path = dir.join("layout.json");
        let mut panes = BTreeMap::new();
        panes.insert(
            1,
            SavedPane {
                tag: Some("sidebar".into()),
                cwd: Some("/tmp".into()),
                no_split: true,
            },
        );
        panes.insert(2, SavedPane::default());
        let saved = Saved::new(
            0,
            vec![SavedWindow {
                name: "main".into(),
                tag: None,
                layout: Node::Split {
                    dir: Split::Horizontal,
                    size: SplitSize::Cells(30),
                    a: Box::new(Node::Leaf(1)),
                    b: Box::new(Node::Leaf(2)),
                },
                focus: 2,
                zoom: false,
                panes,
            }],
        );
        let json = serde_json::to_string(&saved).expect("json");
        store(&path, &json).expect("store");
        assert_eq!(load(&path), Some(saved));
        std::fs::write(&path, "{not json").expect("write");
        assert_eq!(load(&path), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
