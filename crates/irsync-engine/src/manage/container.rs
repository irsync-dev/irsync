//! In a container, only folders mounted from outside it keep their files
//! (ADR-0059, #1199). A folder in the container's own layer is lost when
//! the container is replaced, on every upgrade for one. So there an
//! export must lie on a mount from outside, and the admin folder picker
//! starts at those mounts.
//!
//! irsync knows it runs in a container when `IRSYNC_CONTAINER` is set to
//! `1`, as the image sets it; it does not guess.

use std::path::{Path, PathBuf};

use super::own_folders::real_place;

/// The variable that says irsync runs in a container.
pub const ENV: &str = "IRSYNC_CONTAINER";

/// Filesystem types that hold no files of the host: the kernel's own, the
/// memory-backed ones, and the container's own layer.
const NOT_FROM_THE_HOST: &[&str] = &[
    "autofs",
    "binfmt_misc",
    "bpf",
    "cgroup",
    "cgroup2",
    "configfs",
    "debugfs",
    "devpts",
    "devtmpfs",
    "fusectl",
    "hugetlbfs",
    "mqueue",
    "nsfs",
    "overlay",
    "proc",
    "pstore",
    "ramfs",
    "securityfs",
    "shm",
    "sysfs",
    "tmpfs",
    "tracefs",
];

/// The folders mounted into the container from outside it, where they
/// really are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostMounts {
    points: Vec<PathBuf>,
}

impl HostMounts {
    /// The host's mounts when irsync runs in a container; `None` when it
    /// does not. A mount table that cannot be read counts as none mounted.
    pub fn detect() -> Option<HostMounts> {
        if std::env::var_os(ENV).is_none_or(|v| v != "1") {
            return None;
        }
        Some(HostMounts::from_points(table()))
    }

    /// The mounts at `points`, each as it really is (links resolved).
    pub fn from_points(points: impl IntoIterator<Item = PathBuf>) -> HostMounts {
        let mut points: Vec<PathBuf> = points.into_iter().map(|p| real_place(&p)).collect();
        points.sort();
        points.dedup();
        HostMounts { points }
    }

    /// The mount points, sorted.
    pub fn points(&self) -> &[PathBuf] {
        &self.points
    }

    /// The mount `folder` lies on (is, or lies inside), the deepest one;
    /// `None` when it lies in the container's own layer.
    pub fn holding(&self, folder: &Path) -> Option<&Path> {
        let real = real_place(folder);
        self.points
            .iter()
            .filter(|p| real.starts_with(p))
            .max_by_key(|p| p.components().count())
            .map(PathBuf::as_path)
    }
}

/// The points of the mounts from outside: every directory mounted with a
/// type that holds files, but `/`, which is the container's own.
fn table() -> Vec<PathBuf> {
    #[cfg(feature = "test-hooks")]
    if let Some(list) = std::env::var_os("IRSYNC_TEST_MOUNTS") {
        return std::env::split_paths(&list)
            .filter(|p| !p.as_os_str().is_empty())
            .collect();
    }
    let mounts = crate::platform::mounts::mounts().unwrap_or_else(|e| {
        tracing::warn!("reading the mount table: {e}");
        Vec::new()
    });
    mounts
        .into_iter()
        .filter(from_the_host)
        .map(|m| m.point)
        .collect()
}

/// Whether `m` is a folder mounted from outside the container.
fn from_the_host(m: &crate::platform::mounts::Mount) -> bool {
    m.point != Path::new("/")
        && !NOT_FROM_THE_HOST.contains(&m.fs_type.as_str())
        && m.point.is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::mounts::Mount;

    #[test]
    fn holding_finds_the_deepest_mount_and_nothing_outside() {
        let tmp = tempfile::tempdir().unwrap();
        let root = real_place(tmp.path());
        let data = root.join("data");
        let photos = data.join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        let m = HostMounts::from_points([data.clone(), photos.clone()]);
        assert_eq!(m.holding(&photos.join("2024")), Some(photos.as_path()));
        assert_eq!(m.holding(&data.join("music")), Some(data.as_path()));
        assert_eq!(m.holding(&root.join("datax")), None);
        assert_eq!(m.holding(&root), None);
    }

    #[test]
    fn only_folders_of_a_real_filesystem_count() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let file = dir.join("hosts");
        std::fs::write(&file, "").unwrap();
        let m = |point: &Path, fs_type: &str| Mount {
            point: point.to_path_buf(),
            fs_type: fs_type.to_string(),
        };
        assert!(from_the_host(&m(&dir, "ext4")));
        assert!(from_the_host(&m(&dir, "nfs4")));
        assert!(!from_the_host(&m(Path::new("/"), "ext4")));
        assert!(!from_the_host(&m(&dir, "tmpfs")));
        assert!(!from_the_host(&m(&dir, "overlay")));
        assert!(!from_the_host(&m(&dir, "proc")));
        // A file mounted alone, as /etc/hosts is.
        assert!(!from_the_host(&m(&file, "ext4")));
    }
}
