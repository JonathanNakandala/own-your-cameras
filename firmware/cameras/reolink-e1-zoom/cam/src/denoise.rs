//! The trial boot of the 3D noise reduction graph.
//!
//! A graph that the video processor does not accept stalls every output, a stalled stream resets the camera
//! through the watchdog, and three counted starts select the vendor stack (`docs/recovery.md`).
//! So a start that turns the feature on first writes a marker counting the starts that have not proved healthy,
//! and after [`MAX_UNPROVEN`] of them the next one runs the plain graph. The media loop deletes the marker once
//! both streams delivered for [`crate::pipeline::TRIAL_PROVEN_MS`].
//!
//! One interrupted start (a power cut, a reboot inside the trial) must not turn the feature off for good, so two
//! are allowed; and a plain start that was held back and then ran healthy lowers the count again, so the start
//! after it tries once more. A graph that really does not work therefore costs at most one reset per reboot after
//! the first two, and never the three counted starts.
//!
//! | setting `isp_3dnr` | main stream | unproven starts | this start | marker after |
//! |---|---|---|---|---|
//! | off | any | any | plain graph | removed |
//! | on | not the full sensor frame | any | plain graph | untouched |
//! | on | full sensor frame | 0 or 1 | 3D noise reduction | count raised first, removed when proven |
//! | on | full sensor frame | 2 | plain graph, logged | lowered to 1 once the plain graph has proven healthy |

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Where production keeps the marker (a RAM-only diagnostic run uses `/mnt/tmp`).
pub const MARKER: &str = "/mnt/para/cam-3dnr.trial";
/// The marker of the HDR graph's trial.
pub const HDR_MARKER: &str = "/mnt/para/cam-hdr.trial";
/// The marker of direct capture's trial.
pub const DIRECT_MARKER: &str = "/mnt/para/cam-direct.trial";
/// Starts in a row that may fail to prove healthy before the feature is held back for one start.
pub const MAX_UNPROVEN: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trial {
    path: PathBuf,
    /// What the trial is of, for the log: "3D noise reduction", "HDR" or "direct capture".
    what: &'static str,
}

/// What this start does about 3D noise reduction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Build the plain graph.
    Plain,
    /// Build the graph with 3D noise reduction; the marker is written.
    Trial,
    /// Build the plain graph because the last starts with 3D noise reduction never proved healthy. Once this one
    /// has, [`Trial::allow_another`] gives the next start a new try.
    Held,
}

impl Trial {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            what: "3D noise reduction",
        }
    }

    /// The same trial for the two-frame HDR graph, with its own marker ([`HDR_MARKER`]).
    pub fn hdr(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            what: "HDR",
        }
    }

    /// The same trial for direct capture, with its own marker ([`DIRECT_MARKER`]).
    pub fn direct(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            what: "direct capture",
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Starts that began with 3D noise reduction and never proved healthy. A marker from an older build says
    /// `trial` and counts as one; one that cannot be read counts as too many, so the feature fails closed.
    fn unproven(&self) -> u32 {
        match fs::read_to_string(&self.path) {
            Ok(text) => text.trim().parse().unwrap_or(1),
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(_) => MAX_UNPROVEN,
        }
    }

    /// Decides, with the file effects of the table above. A marker that cannot be written means no trial.
    pub fn decide(&self, wanted: bool, full_size_main: bool) -> Decision {
        if !wanted {
            if self.path.exists() {
                match fs::remove_file(&self.path) {
                    Ok(()) => eprintln!(
                        "denoise: {} is off; the failed-trial marker is cleared",
                        self.what
                    ),
                    Err(e) => eprintln!("denoise: cannot clear {}: {e}", self.path.display()),
                }
            }
            return Decision::Plain;
        }
        if !full_size_main {
            eprintln!(
                "denoise: {} needs the 2592x1944 main stream; running without it",
                self.what
            );
            return Decision::Plain;
        }
        let unproven = self.unproven();
        if unproven >= MAX_UNPROVEN {
            eprintln!(
                "denoise: the last {unproven} starts with {} never proved healthy; running without it this time",
                self.what
            );
            return Decision::Held;
        }
        match self.write(unproven + 1) {
            Ok(()) => Decision::Trial,
            Err(e) => {
                eprintln!(
                    "denoise: cannot write {}: {e}; running without {}",
                    self.path.display(),
                    self.what
                );
                Decision::Plain
            }
        }
    }

    /// The trial is proven: both streams delivered long enough.
    pub fn finish(&self) {
        match fs::remove_file(&self.path) {
            Ok(()) => eprintln!("denoise: {} proven healthy", self.what),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("denoise: cannot clear {}: {e}", self.path.display()),
        }
    }

    /// A held-back start ran healthy without the feature: let the next start try it once more.
    pub fn allow_another(&self) {
        match self.write(MAX_UNPROVEN - 1) {
            Ok(()) => eprintln!("denoise: the next start tries {} again", self.what),
            Err(e) => eprintln!("denoise: cannot write {}: {e}", self.path.display()),
        }
    }

    /// Replaced through a temporary file and synced with its directory, so a reset right after cannot lose it.
    fn write(&self, unproven: u32) -> io::Result<()> {
        let temp = self.path.with_extension("tmp");
        let mut file = fs::File::create(&temp)?;
        writeln!(file, "{unproven}")?;
        file.sync_all()?;
        fs::rename(&temp, &self.path)?;
        match self.path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => fs::File::open(dir)?.sync_all(),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> Trial {
        let d = std::env::temp_dir().join(format!("cam-trial-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Trial::new(d.join("cam-3dnr.trial"))
    }

    #[test]
    fn a_first_start_with_the_setting_on_writes_the_marker_and_runs_the_trial() {
        let t = scratch("first");
        assert_eq!(t.decide(true, true), Decision::Trial);
        assert!(t.path().exists());
    }

    #[test]
    fn one_interrupted_start_is_tried_again_and_the_third_start_is_held_back() {
        let t = scratch("next");
        assert_eq!(t.decide(true, true), Decision::Trial);
        assert_eq!(
            t.decide(true, true),
            Decision::Trial,
            "one reboot inside the trial"
        );
        assert_eq!(t.decide(true, true), Decision::Held);
        assert_eq!(
            t.decide(true, true),
            Decision::Held,
            "until a held start has proven"
        );
    }

    #[test]
    fn a_held_start_that_ran_healthy_earns_one_more_try() {
        let t = scratch("earned");
        assert_eq!(t.decide(true, true), Decision::Trial);
        assert_eq!(t.decide(true, true), Decision::Trial);
        assert_eq!(t.decide(true, true), Decision::Held);
        t.allow_another();
        assert_eq!(t.decide(true, true), Decision::Trial);
        assert_eq!(
            t.decide(true, true),
            Decision::Held,
            "it failed again: one try, not two"
        );
    }

    #[test]
    fn a_marker_from_an_older_build_counts_as_one_failed_start() {
        let t = scratch("legacy");
        fs::write(t.path(), "trial\n").unwrap();
        assert_eq!(t.decide(true, true), Decision::Trial);
        assert_eq!(t.decide(true, true), Decision::Held);
    }

    #[test]
    fn a_proven_trial_clears_the_marker_so_the_next_start_runs_it_again() {
        let t = scratch("proven");
        assert_eq!(t.decide(true, true), Decision::Trial);
        t.finish();
        assert!(!t.path().exists());
        assert_eq!(t.decide(true, true), Decision::Trial);
    }

    #[test]
    fn turning_the_setting_off_clears_a_failed_trial() {
        let t = scratch("off");
        assert_eq!(t.decide(true, true), Decision::Trial);
        assert_eq!(t.decide(false, true), Decision::Plain);
        assert!(!t.path().exists());
        assert_eq!(t.decide(true, true), Decision::Trial);
    }

    #[test]
    fn the_setting_off_touches_nothing_when_there_is_no_marker() {
        let t = scratch("quiet");
        assert_eq!(t.decide(false, true), Decision::Plain);
        assert!(!t.path().exists());
    }

    #[test]
    fn a_main_stream_that_is_not_full_size_runs_plain_and_leaves_the_marker_alone() {
        let t = scratch("small");
        assert_eq!(t.decide(true, false), Decision::Plain);
        assert!(!t.path().exists());
        assert_eq!(t.decide(true, true), Decision::Trial);
        assert_eq!(t.decide(true, false), Decision::Plain);
        assert!(t.path().exists());
    }

    #[test]
    fn a_marker_that_cannot_be_written_means_no_trial() {
        let t = Trial::new("/nonexistent-dir-for-cam-trial/cam-3dnr.trial");
        assert_eq!(t.decide(true, true), Decision::Plain);
    }

    #[test]
    fn finishing_without_a_marker_is_quiet() {
        scratch("nothing").finish();
    }
}
