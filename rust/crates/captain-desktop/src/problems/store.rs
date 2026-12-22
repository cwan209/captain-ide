//! The reports on disk: `<captain home>/desktop-problems/<id>.png` and `<id>.json`, readable by
//! the person only.

use std::fs::{DirBuilder, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use image::RgbaImage;
use serde::{Deserialize, Serialize};

use super::black_out::{Area, paint};

/// What is noted with a picture. No task names here: the picture may show them, but then the
/// person sees them there and can black them out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Problem {
    pub id: String,
    /// The person's sentence.
    pub text: String,
    /// The page's kind ("任务页 › 报告"), never a task's title.
    pub page: String,
    /// Local time, as shown: `2026-12-22 09:41`.
    pub at: String,
    /// App version, macOS version, window size, look, language: one line.
    pub about: String,
    /// These words went out through [`super::send`].
    pub sent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problems {
    dir: PathBuf,
}

impl Problems {
    #[must_use]
    pub fn new(captain_home: &Path) -> Self {
        Self {
            dir: captain_home.join("desktop-problems"),
        }
    }

    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    #[must_use]
    pub fn picture(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.png"))
    }

    fn note(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// Writes a new report, `areas` already painted over. Gives it its id.
    ///
    /// # Errors
    /// The disk said no; nothing half-written is listed later.
    pub fn add(
        &self,
        mut problem: Problem,
        mut picture: RgbaImage,
        areas: &[Area],
    ) -> std::io::Result<Problem> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        paint(&mut picture, areas);
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        // Fixed width, so names sort by time.
        problem.id = (0..1000)
            .map(|n| format!("{ms:015}-{n}"))
            .find(|id| !self.picture(id).exists())
            .unwrap_or_default();
        self.write_picture(&problem.id, &picture)?;
        self.write_note(&problem)?;
        Ok(problem)
    }

    /// New words, and more of the picture blacked out. What was painted over stays so.
    ///
    /// # Errors
    /// The picture cannot be read, or the disk said no.
    pub fn change(&self, problem: &Problem, areas: &[Area]) -> std::io::Result<()> {
        if !areas.is_empty() {
            let mut picture = self.load_picture(&problem.id)?;
            paint(&mut picture, areas);
            self.write_picture(&problem.id, &picture)?;
        }
        self.write_note(problem)
    }

    /// Notes that these words went out, unless the person has changed them since.
    ///
    /// # Errors
    /// The disk said no.
    pub fn mark_sent(&self, gone: &Problem) -> std::io::Result<()> {
        match self.list().into_iter().find(|p| p.id == gone.id) {
            Some(mut p) if p.text == gone.text => {
                p.sent = true;
                self.write_note(&p)
            }
            _ => Ok(()),
        }
    }

    /// # Errors
    /// The picture is missing or is no picture.
    pub fn load_picture(&self, id: &str) -> std::io::Result<RgbaImage> {
        Ok(image::open(self.picture(id))
            .map_err(std::io::Error::other)?
            .to_rgba8())
    }

    /// Oldest first. A report whose picture or note is missing or broken is left out.
    #[must_use]
    pub fn list(&self) -> Vec<Problem> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut out: Vec<Problem> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| {
                let mut one: Problem =
                    serde_json::from_str(&std::fs::read_to_string(&p).ok()?).ok()?;
                // The file's name is the id, whatever the file says.
                p.file_stem()?.to_str()?.clone_into(&mut one.id);
                self.picture(&one.id).is_file().then_some(one)
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Deletes the picture first: it is the part that must not linger.
    ///
    /// # Errors
    /// The picture is still there.
    pub fn delete(&self, id: &str) -> std::io::Result<()> {
        std::fs::remove_file(self.picture(id))?;
        std::fs::remove_file(self.note(id))
    }

    /// Deletes every PDF packed from these reports.
    pub fn delete_pdfs(&self) {
        for e in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            if e.path().extension().is_some_and(|x| x == "pdf") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    fn write_picture(&self, id: &str, picture: &RgbaImage) -> std::io::Result<()> {
        let mut png = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut png, image::ImageFormat::Png)
            .map_err(std::io::Error::other)?;
        write_private(&self.picture(id), png.get_ref())
    }

    fn write_note(&self, problem: &Problem) -> std::io::Result<()> {
        let text = serde_json::to_vec_pretty(problem).map_err(std::io::Error::other)?;
        write_private(&self.note(&problem.id), &text)
    }
}

/// Whole or not at all, and readable by the person only.
///
/// # Errors
/// The disk said no.
pub fn write_private(to: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = to.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    // A leftover from a crash would keep its own mode.
    let _ = std::fs::remove_file(&tmp);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?
        .write_all(bytes)?;
    std::fs::rename(&tmp, to)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use image::Rgba;

    use super::*;

    const BLACK: Rgba<u8> = Rgba([0, 0, 0, 255]);

    fn white() -> RgbaImage {
        RgbaImage::from_pixel(20, 10, Rgba([255, 255, 255, 255]))
    }

    fn half(x: f32) -> Area {
        Area {
            x,
            y: 0.,
            w: 0.5,
            h: 1.,
        }
    }

    fn said(text: &str) -> Problem {
        Problem {
            text: text.into(),
            page: "主页".into(),
            ..Problem::default()
        }
    }

    #[test]
    fn reports_are_kept_in_order_and_private() {
        let tmp = tempfile::tempdir().unwrap();
        let all = Problems::new(tmp.path());
        assert!(all.list().is_empty());
        let a = all.add(said("一"), white(), &[]).unwrap();
        let b = all.add(said("二"), white(), &[]).unwrap();
        assert_eq!(all.list(), [a.clone(), b]);
        for p in [all.picture(&a.id), all.note(&a.id)] {
            assert_eq!(
                std::fs::metadata(p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        all.delete(&a.id).unwrap();
        assert!(!all.picture(&a.id).exists());
        assert_eq!(all.list().len(), 1);
    }

    #[test]
    fn what_was_blacked_out_never_reaches_the_disk_and_stays_black() {
        let tmp = tempfile::tempdir().unwrap();
        let all = Problems::new(tmp.path());
        let mut p = all.add(said("一"), white(), &[half(0.)]).unwrap();
        let saved = all.load_picture(&p.id).unwrap();
        assert_eq!(
            (saved.get_pixel(0, 0), saved.get_pixel(19, 0).0[0]),
            (&BLACK, 255)
        );
        p.text = "改过".into();
        all.change(&p, &[half(0.5)]).unwrap();
        assert!(
            all.load_picture(&p.id)
                .unwrap()
                .pixels()
                .all(|c| *c == BLACK)
        );
        assert_eq!(all.list()[0].text, "改过");
        all.mark_sent(&said("一")).unwrap();
        assert!(!all.list()[0].sent, "another report's words");
        all.mark_sent(&p).unwrap();
        assert!(all.list()[0].sent);
        // Only the picture and the note: no copy from before.
        assert_eq!(std::fs::read_dir(all.dir()).unwrap().count(), 2);
    }

    #[test]
    fn a_broken_note_or_a_lost_picture_is_left_out() {
        let tmp = tempfile::tempdir().unwrap();
        let all = Problems::new(tmp.path());
        let a = all.add(said("一"), white(), &[]).unwrap();
        all.add(said("二"), white(), &[]).unwrap();
        std::fs::remove_file(all.picture(&a.id)).unwrap();
        std::fs::write(all.dir().join("junk.json"), "{").unwrap();
        let left = all.list();
        assert_eq!(
            left.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(),
            ["二"]
        );
    }
}
