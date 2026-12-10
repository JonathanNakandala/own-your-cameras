//! Where the head was left, so a restart need not drive the whole travel into the end stop to find it
//! (`docs/hardware/ptz.md`).
//!
//! The file holds `<pan> <tilt>` and exists only while the head rests where it says: it is removed before the
//! first pulse of a move and written again once the head is still. A power cut mid-move therefore leaves no
//! file, and the next start does a full home. Whatever else moves the head must remove it too (the vendor
//! firmware: `image/start_app`).

use std::io;
use std::path::PathBuf;

use super::{PAN_MAX, Position, TILT_MAX};
use crate::settings::{Disk, FileDisk};

/// Where the production daemon and `cam ptz` keep it.
pub const PATH: &str = "/mnt/para/cam-ptz.pose";
/// A diagnostic run keeps its own, in RAM.
pub const DIAGNOSTIC_PATH: &str = "/mnt/tmp/cam-ptz.pose";

#[derive(Debug)]
pub struct PoseFile {
    path: PathBuf,
    /// What the file says; `None` when it is absent or unusable.
    saved: Option<Position>,
    /// The file is known not to exist, so a move need not touch the flash again.
    gone: bool,
}

impl PoseFile {
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let saved = FileDisk::new(&path)
            .read()
            .ok()
            .flatten()
            .and_then(|text| parse(&text));
        Self {
            path,
            saved,
            gone: false,
        }
    }

    pub fn saved(&self) -> Option<Position> {
        self.saved
    }

    /// Removes the file: the head is about to leave the place it names.
    pub fn forget(&mut self) -> io::Result<()> {
        if self.gone {
            return Ok(());
        }
        match std::fs::remove_file(&self.path) {
            Ok(()) => FileDisk::new(&self.path).sync_dir()?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        self.saved = None;
        self.gone = true;
        Ok(())
    }

    /// Records where the head rests; writes only when that changed.
    pub fn save(&mut self, at: Position) -> io::Result<()> {
        if self.saved == Some(at) {
            return Ok(());
        }
        self.gone = false;
        let mut disk = FileDisk::new(&self.path);
        disk.write_temp(format!("{} {}\n", at.pan, at.tilt).as_bytes())?;
        disk.sync_temp()?;
        disk.rename_temp()?;
        disk.sync_dir()?;
        self.saved = Some(at);
        Ok(())
    }
}

fn parse(text: &str) -> Option<Position> {
    let (pan, tilt) = text.strip_suffix('\n')?.split_once(' ')?;
    let at = Position {
        pan: pan.parse().ok()?,
        tilt: tilt.parse().ok()?,
    };
    (at.pan <= PAN_MAX && at.tilt <= TILT_MAX).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cam-pose-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("cam-ptz.pose")
    }

    #[test]
    fn what_is_saved_is_read_back_and_forgetting_removes_the_file() {
        let path = scratch("roundtrip");
        let at = Position {
            pan: 6195,
            tilt: 650,
        };
        let mut f = PoseFile::open(&path);
        assert_eq!(f.saved(), None);
        f.save(at).unwrap();
        assert_eq!(PoseFile::open(&path).saved(), Some(at));
        f.forget().unwrap();
        assert!(!path.exists());
        assert_eq!(f.saved(), None);
        // and again after a later save
        f.save(at).unwrap();
        f.forget().unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn a_damaged_or_impossible_file_is_no_pose_and_is_still_removed() {
        for (i, text) in ["", "1", "1 2", "a b\n", "7361 0\n", "0 1241\n", "1 2 3\n"]
            .iter()
            .enumerate()
        {
            let path = scratch(&format!("bad{i}"));
            std::fs::write(&path, text).unwrap();
            let mut f = PoseFile::open(&path);
            assert_eq!(f.saved(), None, "{text:?}");
            f.forget().unwrap();
            assert!(!path.exists(), "{text:?}");
        }
    }
}
