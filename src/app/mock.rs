//! Made-up folders, until the window reads real ones.

use std::time::{Duration, SystemTime};

use super::model::Row;

pub fn rows(now: SystemTime) -> Vec<Row> {
    const DAY: u64 = 86_400;
    let row = |name: &str, dir: bool, size: u64, ago: u64| Row {
        name: name.into(),
        dir,
        size: Some(size),
        modified: now.checked_sub(Duration::from_secs(ago)),
        picked: false,
    };
    vec![
        row("Documents", true, 24, 2 * DAY),
        row("Downloads", true, 312, 600),
        row("Music", true, 8, 90 * DAY),
        row("Pictures", true, 1204, 5 * DAY),
        row("projects", true, 17, 3_000),
        row("Videos", true, 42, 400 * DAY),
        row("budget-2026.ods", false, 48_200, 12 * DAY),
        row("holiday.mp4", false, 1_840_000_000, 150 * DAY),
        row("IMG_2041.jpg", false, 4_100_000, 3_000),
        row("IMG_2042.jpg", false, 3_800_000, 2_900),
        row("IMG_2043.jpg", false, 4_400_000, 2_800),
        row("invoice.pdf", false, 182_000, 30 * DAY),
        row("main.rs", false, 9_400, 120),
        row("notes.md", false, 2_300, 40),
        row("backup.tar.zst", false, 612_000_000, 60 * DAY),
        row("song.flac", false, 31_000_000, 700 * DAY),
    ]
}
