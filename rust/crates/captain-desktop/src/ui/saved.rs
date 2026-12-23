//! The app's own small files in Captain's home: what was chosen, sized, or typed and not sent. All
//! best effort: a missing or unreadable file means the default, and a home that cannot be written
//! only costs the next start what was in it.

use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

#[must_use]
pub fn read<T: DeserializeOwned>(file: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()
}

/// Replaces `file` in one step, so a crash while writing leaves the old one.
pub fn write<T: Serialize + ?Sized>(file: &Path, value: &T) {
    if let Ok(text) = serde_json::to_string(value) {
        let tmp = file.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_written_is_read_and_anything_else_is_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("desktop-x.json");
        assert_eq!(read::<Vec<u8>>(&file), None);
        write(&file, &[1_u8, 2]);
        assert_eq!(read(&file), Some(vec![1_u8, 2]));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        std::fs::write(&file, "{half").unwrap();
        assert_eq!(read::<Vec<u8>>(&file), None);
        write(&dir.path().join("no/such/dir.json"), &1);
    }
}
