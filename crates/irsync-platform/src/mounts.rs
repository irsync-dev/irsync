//! The filesystems mounted on this machine, as the kernel lists them. Only
//! Linux is read: irsync asks only inside a container (ADR-0059), and
//! containers run on Linux. Elsewhere the list is empty.

use std::io;
use std::path::PathBuf;

/// One mounted filesystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// Where it is mounted.
    pub point: PathBuf,
    /// Its type, such as `ext4`, `overlay` or `proc`.
    pub fs_type: String,
}

/// The mounts this process sees: `/proc/self/mountinfo` on Linux, none
/// elsewhere.
pub fn mounts() -> io::Result<Vec<Mount>> {
    if cfg!(target_os = "linux") {
        Ok(parse_mountinfo(&std::fs::read_to_string(
            "/proc/self/mountinfo",
        )?))
    } else {
        Ok(Vec::new())
    }
}

/// The mounts in the text of a `mountinfo` file; a line that does not
/// read is left out. Each line holds an id, the parent's id, the device,
/// the root, the mount point, its options, optional fields up to `-`,
/// then the type (proc(5)).
pub fn parse_mountinfo(text: &str) -> Vec<Mount> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(' ').collect();
            let point = fields.get(4)?;
            let dash = fields.iter().skip(6).position(|f| *f == "-")? + 6;
            let fs_type = fields.get(dash + 1)?;
            Some(Mount {
                point: PathBuf::from(unescape(point)),
                fs_type: unescape(fs_type),
            })
        })
        .collect()
}

/// The kernel writes a space, tab, newline and backslash in a name as
/// `\\ooo`, three octal digits.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let octal = b
            .get(i + 1..i + 4)
            .filter(|d| b[i] == b'\\' && d.iter().all(|c| (b'0'..=b'7').contains(c)));
        match octal {
            Some(d) => {
                let v = d.iter().fold(0u32, |v, c| v * 8 + u32::from(c - b'0'));
                out.push(u8::try_from(v).unwrap_or(b'?'));
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCKER: &str = "\
1061 893 0:72 / / rw,relatime master:338 - overlay overlay rw,lowerdir=/l,upperdir=/u
1062 1061 0:75 / /proc rw,nosuid,nodev,noexec,relatime - proc proc rw
1063 1061 0:76 / /dev rw,nosuid - tmpfs tmpfs rw,size=65536k,mode=755
1070 1061 259:2 /var/lib/docker/volumes/c/_data /config rw,relatime - ext4 /dev/nvme0n1p2 rw
1071 1061 259:2 /srv/my\\040photos /data/my\\040photos rw,relatime master:1 shared:2 - ext4 /dev/nvme0n1p2 rw
1072 1061 259:2 /var/lib/docker/containers/x/hosts /etc/hosts rw,relatime - ext4 /dev/nvme0n1p2 rw
not a mountinfo line
";

    #[test]
    fn reads_points_and_types() {
        let m = parse_mountinfo(DOCKER);
        let got: Vec<(&str, &str)> = m
            .iter()
            .map(|m| (m.point.to_str().unwrap(), m.fs_type.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("/", "overlay"),
                ("/proc", "proc"),
                ("/dev", "tmpfs"),
                ("/config", "ext4"),
                ("/data/my photos", "ext4"),
                ("/etc/hosts", "ext4"),
            ]
        );
    }

    #[test]
    fn unescapes_octal_and_leaves_the_rest() {
        assert_eq!(unescape("a\\011b\\134c"), "a\tb\\c");
        assert_eq!(unescape("a\\9b\\"), "a\\9b\\");
    }

    #[test]
    fn this_machine_reads() {
        let m = mounts().unwrap();
        if cfg!(target_os = "linux") {
            assert!(m.iter().any(|m| m.point == std::path::Path::new("/")));
        } else {
            assert!(m.is_empty());
        }
    }
}
