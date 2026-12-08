//! A small record on flash of what each production start did and why it ended.
//!
//! The daemon's log lives in RAM, so the reset that follows a failure erases it. This file keeps, per start, one
//! line when it begins and one when it has stayed healthy for 180 s, and on a failure the reason with the last log
//! lines. A start that has a beginning and nothing else was cut off from outside: a power cut, a reboot, or a hang
//! that stopped the daemon from writing at all. Writes are a few per start, so flash wear does not matter.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const PATH: &str = "/mnt/para/cam-crash.log";
/// The file keeps the newest whole records up to about this size.
const CAP: usize = 24 * 1024;
/// How long the log drain gets to pick up the line that explains a failure.
const SETTLE: Duration = Duration::from_millis(200);
const RECORD: &str = "== ";

static ARMED: OnceLock<PathBuf> = OnceLock::new();

/// Records of this process go to `path`. Only production arms it; everywhere else the calls do nothing.
pub fn arm(path: PathBuf) {
    let _ = ARMED.set(path);
}

/// One line about this start.
pub fn note(line: &str) {
    if let Some(path) = ARMED.get() {
        report(append(path, &record(line, "")));
    }
}

/// A failure, with the log lines that led to it.
pub fn failure(reason: &str) {
    if let Some(path) = ARMED.get() {
        std::thread::sleep(SETTLE);
        report(append(path, &record(reason, &crate::logcap::recent())));
    }
}

fn report(result: io::Result<()>) {
    if let Err(e) = result {
        eprintln!("crash log: {e}");
    }
}

fn record(headline: &str, tail: &str) -> String {
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let up = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split('.').next().map(str::to_owned))
        .unwrap_or_else(|| "?".into());
    let mut text = format!("{RECORD}{} (up {up} s) {headline}\n", utc(unix));
    for line in tail.lines().filter(|l| !l.is_empty()) {
        text.push_str("   ");
        text.push_str(line);
        text.push('\n');
    }
    text
}

/// `YYYY-MM-DD HH:MM:SS UTC`. The camera's clock is only right once NTP has answered.
fn utc(unix: u64) -> String {
    let (days, secs) = (unix / 86_400, unix % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

/// The newest records of `old` plus `new` that fit the cap; the new record is always kept whole.
fn trimmed(old: &str, new: &str) -> String {
    let mut all = format!("{old}{new}");
    while all.len() > CAP {
        match all.find(&format!("\n{RECORD}")) {
            Some(next) if all.len() - next > new.len() => all.drain(..=next),
            _ => return new.to_owned(),
        };
    }
    all
}

/// Written through a temporary file, synced with its directory, so a reset cannot leave half a file.
fn append(path: &Path, new: &str) -> io::Result<()> {
    let old = fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let temp = path.with_extension("tmp");
    let mut file = fs::File::create(&temp)?;
    file.write_all(trimmed(&old, new).as_bytes())?;
    file.sync_all()?;
    fs::rename(&temp, path)?;
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => fs::File::open(dir)?.sync_all(),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_civil_utc() {
        assert_eq!(utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(utc(951_782_399), "2000-02-28 23:59:59 UTC");
        assert_eq!(utc(1_709_251_200), "2024-03-01 00:00:00 UTC");
    }

    #[test]
    fn records_accumulate_and_the_oldest_whole_ones_go_first() {
        let dir = std::env::temp_dir().join(format!("cam-crashlog-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cam-crash.log");
        append(&path, &record("start one", "")).unwrap();
        append(&path, &record("failed", "line a\nline b")).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("start one") && text.contains("failed\n   line a\n   line b\n"));
        for n in 0..400 {
            append(
                &path,
                &record(&format!("start {n} {}", "x".repeat(100)), ""),
            )
            .unwrap();
        }
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.len() <= CAP, "{}", text.len());
        assert!(text.starts_with(RECORD), "no half record at the top");
        assert!(text.contains("start 399 ") && !text.contains("start one"));
        // A single record larger than the cap is still kept.
        let huge = record(&"y".repeat(CAP + 10), "");
        append(&path, &huge).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), huge);
    }
}
