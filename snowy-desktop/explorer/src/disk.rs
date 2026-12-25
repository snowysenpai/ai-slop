//! Notices when the disk that files come from or go to is no longer there.

use std::path::{Path, PathBuf};

use gtk::gio;
use gtk::prelude::*;

#[derive(Debug, PartialEq)]
pub struct Disk {
    pub name: String,
    device: String,
    mount: PathBuf,
}

const MOUNTS: &str = "/proc/self/mountinfo";

impl Disk {
    /// The disk that holds a file, if it is on this computer.
    pub fn of(file: &gio::File) -> Option<Self> {
        let path = file.path()?;
        // A file that does not exist yet is on the disk of the folder around it.
        let path = path.ancestors().find_map(|p| p.canonicalize().ok())?;
        find(&std::fs::read_to_string(MOUNTS).ok()?, &path)
    }

    pub fn is_gone(&self) -> bool {
        if self.device.starts_with("/dev/") && !Path::new(&self.device).exists() {
            return true;
        }
        // Without the list nothing is known.
        let Ok(mounts) = std::fs::read_to_string(MOUNTS) else { return false };
        find(&mounts, &self.mount).is_none_or(|now| now.device != self.device || now.mount != self.mount)
    }

    #[cfg(test)]
    pub fn unplugged() -> Self {
        Self { name: "Stick".into(), device: "/dev/snowy-no-such-disk".into(), mount: "/".into() }
    }
}

/// Looks in the list of mounts for the one a path is on.
fn find(mounts: &str, path: &Path) -> Option<Disk> {
    let mut best: Option<Disk> = None;
    for line in mounts.lines() {
        // "36 35 98:0 /root /mnt rw,noatime master:1 - ext3 /dev/sda1 rw"
        let Some((left, right)) = line.split_once(" - ") else { continue };
        let (Some(mount), Some(device)) = (left.split(' ').nth(4), right.split(' ').nth(1)) else { continue };
        let mount = plain(mount);
        // Of two mounts at one place the later one is seen.
        if path.starts_with(&mount) && best.as_ref().is_none_or(|b| mount.starts_with(&b.mount)) {
            let name = mount.file_name().map_or_else(|| "The disk of the system".into(), |n| n.to_string_lossy().into_owned());
            best = Some(Disk { name, device: plain(device).to_string_lossy().into_owned(), mount });
        }
    }
    best
}

/// Spaces and such are written like "\040".
fn plain(text: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let bytes = text.as_bytes();
    let (mut out, mut at) = (Vec::with_capacity(bytes.len()), 0);
    while at < bytes.len() {
        let code = (bytes[at] == b'\\').then(|| text.get(at + 1..at + 4)).flatten().and_then(|c| u8::from_str_radix(c, 8).ok());
        out.push(code.unwrap_or(bytes[at]));
        at += if code.is_some() { 4 } else { 1 };
    }
    std::ffi::OsString::from_vec(out).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "1 0 0:30 /root / rw shared:1 - btrfs /dev/nvme0n1p3 rw\n\
        2 1 0:40 / /run rw shared:2 - tmpfs tmpfs rw\n\
        3 2 8:1 / /run/media/me/My\\040Disk rw shared:3 - fuseblk /dev/sda1 rw\n";

    #[test]
    fn the_nearest_mount_counts() {
        let disk = find(LIST, Path::new("/run/media/me/My Disk/a/b")).unwrap();
        assert_eq!((disk.name.as_str(), disk.device.as_str()), ("My Disk", "/dev/sda1"));
        assert_eq!(find(LIST, Path::new("/run/media/me/My Disk 2")).unwrap().device, "tmpfs");
        assert_eq!(find(LIST, Path::new("/home")).unwrap().device, "/dev/nvme0n1p3");
    }

    #[test]
    fn a_disk_that_is_there_is_not_gone() {
        assert!(!Disk::of(&gio::File::for_path("/dev/shm/new")).unwrap().is_gone());
        assert!(!Disk::of(&gio::File::for_path("/usr/new")).unwrap().is_gone());
        assert!(Disk::unplugged().is_gone());
    }
}
