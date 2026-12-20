//! A headless flood benchmark of the pane's hot path (parse into the `Screen`, then read a frame
//! for the painter about 30 times per second of output), so a change that makes flooding panes
//! slow fails CI instead of being found on the Mac mini. Platform-free: no window, no GPU.
//!
//! The floor is far below what this measures (shared CI runners vary 2–3x, debug builds 10x):
//! it catches an order-of-magnitude regression, not noise. `CAPTAIN_DESKTOP_BENCH_MB` sets the size.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::time::Instant;

use captain_desktop::term::cells::frame;
use captain_desktop::term::palette::Palette;
use captain_mux::screen::Screen;

/// Output per frame read: ~11 MB/s at ~30 frames/s per pane on the Mac mini (G0-a report).
const PER_FRAME: usize = 384 * 1024;
const CHUNK: usize = 64 * 1024;

fn flood(mb: usize) -> Vec<u8> {
    let line = "中文 emoji 😀 ❤️ ╭─╮ \x1b[31mred\x1b[0m \x1b[1;38;2;10;200;90mtrue\x1b[0m 0123456789 pane\r\n";
    let mut out = Vec::with_capacity(mb * 1024 * 1024 + line.len());
    while out.len() < mb * 1024 * 1024 {
        out.extend_from_slice(line.as_bytes());
    }
    out
}

/// One pass over `data`: MB/s and the number of frames read.
fn run(data: &[u8]) -> (f64, u32) {
    let palette = Palette::default();
    let mut screen = Screen::new(160, 48, 10_000);
    let started = Instant::now();
    let mut frames = 0u32;
    let mut since_frame = 0;
    for chunk in data.chunks(CHUNK) {
        let _ = screen.write(chunk);
        since_frame += chunk.len();
        if since_frame >= PER_FRAME {
            since_frame = 0;
            let f = frame(&screen, &palette, true);
            assert_eq!(f.lines.len(), 48);
            frames += 1;
        }
    }
    let secs = started.elapsed().as_secs_f64();
    #[allow(clippy::cast_precision_loss)]
    let mbps = data.len() as f64 / secs / 1_048_576.0;
    (mbps, frames)
}

#[test]
fn a_flooding_pane_keeps_up() {
    let mb: usize = std::env::var("CAPTAIN_DESKTOP_BENCH_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4);
    let data = flood(mb);
    // Best of three: a busy shared runner slows a run down, it never speeds one up, so the fastest
    // run is the closest to what the code can do (one run measured 0.8 MB/s on #513, a rerun passed).
    let runs: Vec<(f64, u32)> = (0..3).map(|_| run(&data)).collect();
    let (mbps, frames) = runs
        .iter()
        .copied()
        .fold((0.0, 0), |best, r| if r.0 > best.0 { r } else { best });
    let floor = if cfg!(debug_assertions) {
        FLOOR_DEBUG
    } else {
        FLOOR_RELEASE
    };
    let all: Vec<String> = runs.iter().map(|r| format!("{:.1}", r.0)).collect();
    // For the CI log; the assertion is the gate.
    println!(
        "flood bench: {mb} MB x3, {frames} frames, best {mbps:.1} MB/s of [{}] (floor {floor})",
        all.join(", ")
    );
    assert!(
        mbps >= floor,
        "pane hot path too slow: {mbps:.1} MB/s < {floor} MB/s"
    );
}

// 12.7 MB/s debug, 59 MB/s release on a 4-core cloud box (12/20): about a quarter of that.
#[cfg(not(target_os = "macos"))]
const FLOOR_DEBUG: f64 = 3.0;
// GitHub's macOS runners ran the debug build at 1.0-1.1 MB/s on PRs #493 and #510 (and above 3 on
// others): the shared VMs swing 3x, so the gate there only catches a large regression.
#[cfg(target_os = "macos")]
const FLOOR_DEBUG: f64 = 0.5;
const FLOOR_RELEASE: f64 = 15.0;
