//! `AirDrop`, through macOS's own window: the person picks the device there, so this sends nothing by
//! itself. It runs in `osascript` because `AppKit`'s sharing calls are `unsafe` in Rust.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::{t, tf};

const SCRIPT: &str = include_str!("airdrop.js");

/// Opens the `AirDrop` window for `file` and waits until it closes.
///
/// # Errors
/// What to tell the person. `Ok` does not mean the file arrived: macOS answers a cancel the same
/// way as a finished transfer.
pub fn open(file: &Path) -> Result<(), String> {
    let status = Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", SCRIPT])
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match status.map(|s| s.code()) {
        Ok(Some(0 | 5)) => Ok(()),
        Ok(Some(2 | 3)) => Err(t!(
            "这台 Mac 不能用 AirDrop。点“在 Finder 里显示”，再用别的办法传",
            "AirDrop is not available on this Mac. Click “Show in Finder” and move the file another way"
        )
        .to_owned()),
        Ok(code) => Err(failed(&code.map_or_else(|| "?".to_owned(), |c| c.to_string()))),
        Err(e) => Err(failed(&e.to_string())),
    }
}

fn failed(why: &str) -> String {
    tf!(
        "AirDrop 没成功（{}）。点“在 Finder 里显示”，再用别的办法传",
        "AirDrop failed ({}). Click “Show in Finder” and move the file another way",
        why
    )
}
