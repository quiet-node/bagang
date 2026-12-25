//! Helpers shared by the tests of every module.

use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::Command;

/// Whether an invariant test waives one of its checks for this case, until the open `money-loss` ticket `issue` is fixed.
///
/// An invariant test skips or weakens a check only through this function, with `issue` written as a number at the call, so a search for its name finds every exemption and the ticket each one waits on (issue #214). It returns `applies`; a call that names no ticket or gives no reason panics.
pub(crate) fn exempt_until_fixed(issue: u32, reason: &str, applies: bool) -> bool {
    assert!(issue > 0, "an exemption cites a ticket");
    assert!(!reason.trim().is_empty(), "an exemption says why");
    applies
}

/// A disk of a few megabytes that a test mounts for itself and fills, unmounted when dropped, also while a test panics.
pub(crate) struct SmallDisk {
    folder: tempfile::TempDir,
}

impl SmallDisk {
    /// Mounts an empty disk of `mebibytes` on a new temporary folder. A mount needs rights over the machine, so it happens only on GitHub's Linux machine, where a mount that fails fails the test. Anywhere else it says so and returns none, and the test ends there.
    pub(crate) fn mount(mebibytes: u32) -> Option<Self> {
        let on_github = std::env::var_os("GITHUB_ACTIONS").is_some_and(|value| value == "true");
        if !(cfg!(target_os = "linux") && on_github) {
            eprintln!(
                "skipped: this test fills a small disk that it mounts, and it mounts one only on GitHub's Linux machine"
            );
            return None;
        }
        let folder = tempfile::tempdir().unwrap();
        let options = format!(
            "size={mebibytes}m,mode=0700,uid={},gid={},nosuid,nodev,noexec",
            rustix::process::getuid().as_raw(),
            rustix::process::getgid().as_raw(),
        );
        let mounted = Command::new("sudo")
            .args(["-n", "mount", "-t", "tmpfs", "-o", &options, "tmpfs"])
            .arg(folder.path())
            .status()
            .unwrap();
        assert!(mounted.success(), "the small disk is not mounted");
        Some(Self { folder })
    }

    pub(crate) fn path(&self) -> &Path {
        self.folder.path()
    }

    /// The bytes free on the disk.
    fn free(&self) -> u64 {
        let disk = rustix::fs::statvfs(self.path()).unwrap();
        disk.f_bavail * disk.f_frsize
    }

    /// Takes back the room that `leave` took.
    pub(crate) fn clear(&self) {
        fs::File::create(self.path().join("filler")).unwrap();
    }

    /// Leaves `free` bytes free on the disk, a whole number of its blocks, by writing one file that takes the rest.
    pub(crate) fn leave(&self, free: u64) {
        let mut file = fs::File::create(self.path().join("filler")).unwrap();
        let taken = self.free().checked_sub(free).unwrap();
        std::io::copy(&mut std::io::repeat(0).take(taken), &mut file).unwrap();
        assert_eq!(self.free(), free);
    }
}

impl Drop for SmallDisk {
    fn drop(&mut self) {
        let unmounted = Command::new("sudo")
            .args(["-n", "umount"])
            .arg(self.path())
            .status();
        // A second panic would end the process and hide the first.
        if !std::thread::panicking() {
            assert!(
                unmounted.unwrap().success(),
                "the small disk is not unmounted"
            );
        }
    }
}

#[cfg(test)]
mod tests;
