//! A leak in `libhdal`, cleaned up after every init. `hd_logger_init_p` attaches the logger's 24-byte shared memory
//! (key `0x474f4c48`, a process-shared mutex) with `shmat`, and `hd_logger_uninit_p` never calls `shmdt` [D]: each
//! graph rebuild left one more mapping and its page behind [V]. Once a new init has pointed the library at a new
//! attachment, the older ones are unreachable and are detached.

const NAME: &str = "/SYSV474f4c48";

/// Where the logger's shared memory is attached, from the text of `/proc/self/maps`.
fn attachments(maps: &str) -> Vec<usize> {
    maps.lines()
        .filter(|line| line.contains(NAME))
        .filter_map(|line| usize::from_str_radix(line.split('-').next()?, 16).ok())
        .collect()
}

/// The attachments nothing points to any more: those from before an init that made a new one. If it made none, the
/// library may still be using an old one, and all stay.
fn orphaned(before: &[usize], after: &[usize]) -> Vec<usize> {
    if after.iter().all(|a| before.contains(a)) {
        return Vec::new();
    }
    after
        .iter()
        .copied()
        .filter(|a| before.contains(a))
        .collect()
}

pub(super) fn snapshot() -> Vec<usize> {
    std::fs::read_to_string("/proc/self/maps").map_or_else(|_| Vec::new(), |m| attachments(&m))
}

/// Call after a successful `hd_common_init`, with the [`snapshot`] taken before it.
pub(super) fn detach_orphans(before: &[usize]) {
    for address in orphaned(before, &snapshot()) {
        detach(address);
    }
}

#[cfg(target_arch = "arm")]
fn detach(address: usize) {
    // SAFETY: an attachment of the logger's segment that the library overwrote its only pointer to.
    if unsafe { libc::shmdt(address as *const libc::c_void) } != 0 {
        eprintln!("HDAL logger: shmdt at {address:#x} failed");
    }
}

#[cfg(not(target_arch = "arm"))]
fn detach(_: usize) {}

#[cfg(test)]
mod tests {
    use super::*;

    const MAPS: &str = "\
00429000-00460000 r--p 00000000 00:0e 1302       /mnt/tmp/cam
76a6e000-76a6f000 rw-s 00000000 00:05 294921     /SYSV474f4c48 (deleted)
76a6f000-76a70000 rw-s 00000000 00:05 294921     /SYSV474f4c48 (deleted)
76ef7000-76ef8000 rw-s 06ea7000 00:06 1035       /dev/nvtmpp
";

    #[test]
    fn only_the_loggers_segment_is_found() {
        assert_eq!(attachments(MAPS), [0x76a6e000, 0x76a6f000]);
    }

    #[test]
    fn a_new_attachment_orphans_the_old_ones_and_only_those() {
        assert_eq!(orphaned(&[1], &[1, 2]), [1]);
        assert_eq!(orphaned(&[], &[2]), [] as [usize; 0]);
    }

    #[test]
    fn without_a_new_attachment_nothing_is_detached() {
        assert!(orphaned(&[1], &[1]).is_empty());
        assert!(orphaned(&[], &[]).is_empty());
    }
}
