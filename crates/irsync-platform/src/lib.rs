//! Every call into the operating system: what its errors mean and how names
//! become bytes. `tests/platform_rule.rs` holds the rest of the crate to
//! naming no platform API, so a new platform is one new file here.
//!
//! The interface is plain functions and [`Dir`], a directory held open
//! that every operation below a root goes through by a single name; one
//! implementation exists per build.
//!
//! Positional reads and writes (`read_at`, `write_at`, `read_exact_at`,
//! `write_all_at`) take their offset and never rely on the file's
//! position. On Unix they leave it as it was; on Windows they move it.

pub mod mounts;
pub mod paths;
pub mod service_types;
/// Helpers for tests, in this crate and in others.
#[doc(hidden)]
pub mod testdir;
pub mod wtf8;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

/// The tests of [`Dir`], on every platform.
#[cfg(test)]
mod dir_tests;

/// The kind of system a build runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Unix,
    Windows,
}

impl Platform {
    /// The platform of this build.
    #[cfg(unix)]
    pub const CURRENT: Platform = Platform::Unix;
    /// The platform of this build.
    #[cfg(windows)]
    pub const CURRENT: Platform = Platform::Windows;

    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Unix => "unix",
            Platform::Windows => "windows",
        }
    }

    /// The name a message to the user gives this kind of system, as in
    /// "not available on Windows yet".
    pub const fn name(self) -> &'static str {
        match self {
            Platform::Unix => "Unix",
            Platform::Windows => "Windows",
        }
    }

    /// Whether files carry a permission mode a receiver can set (`-p`).
    /// Windows has none, so a receiver there leaves modes alone, as the
    /// user did not ask for them; setting one stays an error in the
    /// platform calls ([`Dir::set_mode`] and the rest), never a silent
    /// success.
    pub const fn has_modes(self) -> bool {
        match self {
            Platform::Unix => true,
            Platform::Windows => false,
        }
    }

    /// The separator this kind of system writes between the components of
    /// a path: `/` on Unix, `\` on Windows.
    pub const fn separator(self) -> u8 {
        match self {
            Platform::Unix => b'/',
            Platform::Windows => b'\\',
        }
    }

    /// Whether two different spellings may name one directory: on Windows
    /// a name in another case (NTFS folds case by default) or an 8.3 short
    /// name. Where they may, the daemon also checks the directories a
    /// request passes through by identity (see `daemon::inner_export`).
    /// Not on Unix, where irsync makes no such check (a case-insensitive
    /// macOS volume has the same gap; recorded, not handled here).
    pub const fn names_may_alias(self) -> bool {
        match self {
            Platform::Unix => false,
            Platform::Windows => true,
        }
    }

    /// Whether resolving a path by name says less than it does on Unix:
    /// on Windows `..` is taken away with the name before it by the text
    /// alone (`missing\..\x` is `x`, whether `missing` is there or not),
    /// and a name below a file reads as missing rather than as "not a
    /// directory". Where it does, a caller that must refuse such a path
    /// checks the directories on the way itself; Unix needs no such check.
    pub const fn resolves_paths_lexically(self) -> bool {
        match self {
            Platform::Unix => false,
            Platform::Windows => true,
        }
    }

    /// Whether a name of no kind irsync knows ([`Kind::Other`]) is a link
    /// of a kind irsync does not copy: on Windows a reparse point other
    /// than a symlink (a junction, a mounted folder, a cloud placeholder).
    /// A sender leaves those out of its listing and counts them. On Unix
    /// such a name (none of the POSIX kinds) is listed as a regular file,
    /// as it always was.
    pub const fn other_kind_is_a_link(self) -> bool {
        match self {
            Platform::Unix => false,
            Platform::Windows => true,
        }
    }

    /// Whether irsync sets servers up over ssh here: `irsync pair` (ssh
    /// onboarding) and its server side `irsync ssh-setup` (ssh setup, which
    /// also makes the daemon a user service). Not on Windows yet, where
    /// both are refused before they do anything.
    pub const fn onboards_over_ssh(self) -> bool {
        match self {
            Platform::Unix => true,
            Platform::Windows => false,
        }
    }

    /// Whether `irsync setup` sets the web admin panel up here (ADR-0059).
    /// Not on Windows yet: only the daemon runs as a Windows service there.
    pub const fn sets_up_a_panel(self) -> bool {
        match self {
            Platform::Unix => true,
            Platform::Windows => false,
        }
    }

    /// Whether `irsync setup` sets a daemon up here: makes its key and runs
    /// it as a user service, a Windows service, or in the background.
    pub const fn sets_up_a_daemon(self) -> bool {
        match self {
            Platform::Unix => true,
            // As a Windows service (ADR-0071).
            Platform::Windows => true,
        }
    }

    /// Whether the byte `b` separates the components of a path on this kind
    /// of system: `/` on Unix; `\` and `/` on Windows. Both are ASCII, so
    /// they never occur inside a longer UTF-8 or WTF-8 sequence.
    pub const fn is_separator(self, b: u8) -> bool {
        match self {
            Platform::Unix => b == b'/',
            Platform::Windows => b == b'/' || b == b'\\',
        }
    }
}

/// The kind of manager that starts a user's own services, so the daemon
/// `irsync pair` sets up starts again after a reboot. A Windows service is
/// the third kind, once the daemon runs on Windows (#277's design).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceManager {
    /// A systemd user instance (Linux).
    Systemd,
    /// launchd (macOS).
    Launchd,
}

/// The user service manager this kind of system has, if irsync knows one:
/// systemd on Linux, launchd on macOS, none elsewhere (FreeBSD and Windows
/// for now). Whether this session can reach it is the caller's to check.
pub const fn service_manager() -> Option<ServiceManager> {
    if cfg!(target_os = "linux") {
        Some(ServiceManager::Systemd)
    } else if cfg!(target_os = "macos") {
        Some(ServiceManager::Launchd)
    } else {
        None
    }
}

/// Whether this CPU has instructions for AES-GCM: AES itself and the
/// carry-less multiply its checksum needs. Without them AES-GCM runs in
/// plain code and ChaCha20-Poly1305 is much faster. False on a kind of CPU
/// this does not know.
pub fn has_aes_instructions() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    return std::arch::is_x86_feature_detected!("aes")
        && std::arch::is_x86_feature_detected!("pclmulqdq");
    // "aes" covers both here (FEAT_AES and FEAT_PMULL).
    #[cfg(target_arch = "aarch64")]
    return std::arch::is_aarch64_feature_detected!("aes");
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")))]
    return false;
}

/// The directory the daemon's own log goes in: `~/Library/Logs/irsync` on
/// macOS, where the Console app shows it, when there is a home; else the
/// state directory `state_dir`.
pub fn daemon_log_dir(
    home: Option<&std::path::Path>,
    state_dir: &std::path::Path,
) -> std::path::PathBuf {
    match home {
        Some(h) if cfg!(target_os = "macos") => h.join("Library/Logs/irsync"),
        _ => state_dir.to_path_buf(),
    }
}

/// Whether this system opens a path below a directory in one call
/// ([`Dir::open_beneath`]: `openat2` on Linux, `openat` with
/// `O_NOFOLLOW_ANY` on macOS). Elsewhere that call always gives `None`,
/// and callers walk the path component by component.
pub const fn opens_beneath_in_one_call() -> bool {
    cfg!(any(target_os = "linux", target_os = "macos"))
}

/// Whether a volume of this system holds only names that are valid UTF-8:
/// on macOS one that is not fails with "Illegal byte sequence". Other Unix
/// systems store any bytes; Windows has a rule of its own (WTF-8).
pub const fn names_are_utf8() -> bool {
    cfg!(target_os = "macos")
}

/// How many files and directories a process opens at once below a root
/// when the config does not say (`concurrent_opens`); 0: no limit. On
/// macOS concurrent opens wait on locks the process shares, and a few at
/// a time cost the kernel a third of the time hundreds do (#1051).
pub const fn default_concurrent_opens() -> u32 {
    if cfg!(target_os = "macos") {
        2
    } else {
        0
    }
}

/// Whether the system's `tar` writes extended attributes as records of
/// their own unless given `--no-xattrs`: macOS's bsdtar does. GNU tar on a
/// server warns about each, and a Mac server may put quarantine back on the
/// program. Elsewhere the flag is left out: BusyBox tar and GNU tar before
/// 1.27 refuse it.
pub const fn tar_writes_xattrs() -> bool {
    cfg!(target_os = "macos")
}

/// Whether this system may refuse a program the local network: macOS 15 and
/// later do (Local Network privacy), and the send then fails with "No route
/// to host".
pub const fn may_block_local_network() -> bool {
    cfg!(target_os = "macos")
}

/// Whether a send from a UDP socket bound to all addresses costs the kernel
/// several times what it does from one bound to a single address: macOS,
/// about five times (#1106). Nothing asks at present: the sockets that
/// avoid the cost are off (#1303).
pub const fn wildcard_send_is_slow() -> bool {
    cfg!(target_os = "macos")
}

/// How the count of this process's open descriptors that the `sysinfo`
/// crate gives compares with the real count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FdCount {
    /// The real count.
    Exact,
    /// One too many: reading `/proc/self/fd` holds one descriptor for a
    /// moment (Linux).
    OneForTheReader,
}

/// How this system's count of open descriptors compares with the real one.
pub const FD_COUNT: FdCount = if cfg!(target_os = "linux") {
    FdCount::OneForTheReader
} else {
    FdCount::Exact
};

/// Which system this is, by name: for telling the user or a peer (the UDP
/// buffer hint and its wire form). For a difference in behaviour, add a
/// named answer like those above instead of matching on this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Linux,
    MacOs,
    FreeBsd,
    OtherUnix,
    Windows,
}

impl Os {
    /// The system this build runs on.
    pub const CURRENT: Os = if cfg!(target_os = "linux") {
        Os::Linux
    } else if cfg!(target_os = "macos") {
        Os::MacOs
    } else if cfg!(target_os = "freebsd") {
        Os::FreeBsd
    } else if cfg!(windows) {
        Os::Windows
    } else {
        Os::OtherUnix
    };
}

/// What an operating-system error means to the caller, as [`cause`] reads
/// it. Callers match on these instead of on error numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// A link where the call was told not to follow one.
    LinkRefused,
    /// No such name.
    NotThere,
    /// The name exists already.
    AlreadyThere,
    /// A component that should be a directory is not one.
    NotADirectory,
    /// A directory where something else was expected.
    IsADirectory,
    /// A directory to remove still holds entries.
    NotEmpty,
    /// A rename or link across file systems.
    CrossDevice,
    /// This process, or the system, is out of open files for the moment.
    OutOfHandles,
    /// Another handle holds the file in a way that forbids the call. Never
    /// on Unix.
    InUse,
    /// The file system or the system does not do this.
    NotSupported,
    /// Anything else.
    Other,
}

/// What a name in a directory is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Symlink,
    Fifo,
    CharDev,
    BlockDev,
    Socket,
    Other,
}

/// The `st_mode` kind bits of `kind` (`S_IFREG` and the rest); none for
/// [`Kind::Other`]. With [`Stat::mode`] they make the whole `st_mode` a
/// listing carries, so they are part of the wire format: the same on every
/// system, Windows included. They are POSIX's traditional values, which
/// Linux, macOS and FreeBSD all use (a Unix test holds them to `libc`'s).
pub fn mode_of_kind(kind: Kind) -> u32 {
    match kind {
        Kind::File => 0o100000,
        Kind::Dir => 0o040000,
        Kind::Symlink => 0o120000,
        Kind::Fifo => 0o010000,
        Kind::CharDev => 0o020000,
        Kind::BlockDev => 0o060000,
        Kind::Socket => 0o140000,
        Kind::Other => 0,
    }
}

/// Where irsync keeps its files by default (see `default_locations`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locations {
    /// The config file, `irsync.toml`; the daemon's key sits beside it.
    /// `None` when the system names no folder for it.
    pub config: Option<std::path::PathBuf>,
    /// The state directory (indexes, locks, the daemon's log). `None`
    /// when the system names no folder for it.
    pub state: Option<std::path::PathBuf>,
    /// The client key, `[defaults] identity` when the config names none.
    /// On Unix beside the config; on Windows `%USERPROFILE%\.irsync\id_ed25519`,
    /// else beside the config. `None` when there is neither.
    pub identity: Option<std::path::PathBuf>,
}

/// This process's resource usage so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// CPU time in user mode.
    pub cpu_user: std::time::Duration,
    /// CPU time in the kernel.
    pub cpu_sys: std::time::Duration,
    /// The peak resident memory, in bytes.
    pub max_rss: u64,
    /// Page faults served without reading from disk, such as for memory
    /// the process touches for the first time.
    pub minor_faults: u64,
}

/// The receive queue of one UDP socket of this process, as
/// [`udp_socket_use`] reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UdpSocketUse {
    /// The address the socket is bound to.
    pub addr: std::net::SocketAddr,
    /// Tells this socket from a later one bound to the same address.
    pub id: u64,
    /// What waits to be read, in the unit of `limit`.
    pub queued: u64,
    /// The most that can wait. `None` on Linux, whose report leaves it
    /// out: there it is the `SO_RCVBUF` the kernel reads back, which is
    /// twice what it granted.
    pub limit: Option<u64>,
    /// Packets dropped because the queue was full, since the socket was
    /// made; `None` where the system does not count them per socket.
    pub drops: Option<u64>,
}

/// What the operating system calls itself, for a report. Each field is
/// empty when it cannot be found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OsInfo {
    /// The product name, such as `Ubuntu 24.04.1 LTS`, `macOS` or `Windows 11 Pro`.
    pub name: String,
    /// The version, such as `15.1` or `24H2`; empty where the name has it.
    pub version: String,
    /// The kernel release, such as `6.8.0-45-generic #45-Ubuntu SMP`.
    pub kernel: String,
}

/// Which names that are not the same bytes a directory takes for one name
/// ([`Dir::folding`]). Where it does so, a receiver refuses a new name that
/// is the same as one already in its directory, instead of writing over
/// that one. The default: none, each name is its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Folding {
    /// Names that differ only in case.
    pub case: bool,
    /// Names that differ only in Unicode form: `é` as one character (NFC)
    /// or as `e` and an accent (NFD). With `case` too, case is then folded
    /// in full, as APFS does: `ß` is `ss`.
    pub forms: bool,
}

impl Folding {
    /// What directories of this system do unless they say otherwise: for
    /// one that is not there yet.
    pub const USUAL: Folding = Folding {
        case: cfg!(any(windows, target_os = "macos")),
        forms: cfg!(target_os = "macos"),
    };

    /// Whether any two different names are one.
    pub const fn any(self) -> bool {
        self.case || self.forms
    }
}

/// What a session needs to know about the volume its tree lies on, as
/// [`check_root`] finds it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Volume {
    /// How the volume keeps modification times.
    pub times: Times,
    /// The volume holds no hard links (FAT32 and exFAT), and no symlinks
    /// either, except on macOS, which makes them there in a way of its own.
    pub no_links: bool,
    /// The volume holds no permission modes, owners or groups (FAT32 and
    /// exFAT): on Unix every file there has those the volume was mounted
    /// with, and setting others does nothing or fails.
    pub no_perms: bool,
    /// The system keeps extended attributes, which the volume cannot hold,
    /// in a file `._NAME` next to each file or directory `NAME` that has
    /// some (the AppleDouble format): macOS on FAT32 and exFAT.
    pub side_files: bool,
    /// The volume may list a name in another Unicode form than it was made
    /// with: macOS on HFS+, FAT32 and exFAT turns `é` into `e` and an
    /// accent. A name there in another form than the source's may then be
    /// the source's own, from an earlier run.
    pub rewrites_forms: bool,
}

impl Volume {
    /// A FAT32 or exFAT volume that keeps times as `times` says.
    pub fn fat(times: Times) -> Volume {
        Volume {
            times,
            no_links: true,
            no_perms: true,
            side_files: false,
            rewrites_forms: false,
        }
    }
}

/// How a volume keeps modification times. FAT32 and exFAT also keep only
/// those from 1980 to 2107 (irsync goes to 2099 on Unix); how they round depends on the system that
/// writes them, not on the volume alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Times {
    /// As finely as the system's own file systems do.
    #[default]
    Fine,
    /// In whole seconds, without the part of a second a time is set with:
    /// ext4 made with 128-byte inodes, ext3, HFS+. Found on Unix by
    /// [`keeps_whole_seconds`].
    Seconds,
    /// In steps of 2 seconds, rounded up: FAT32 and exFAT on Windows.
    FatUp,
    /// In steps of 2 seconds, rounded down: FAT on Unix.
    FatDown,
    /// In steps of 10 ms, rounded down: exFAT on Unix.
    FatHundredths,
}

/// Whether the stat of a directory says its volume keeps times in whole
/// seconds: neither its change time nor its modification time has a part
/// of a second. No call says how finely a volume keeps times, and only
/// the kernel sets a change time, from a clock that is almost never on a
/// whole second: on a volume that keeps finer times, a change time with
/// no part of a second comes about once in a billion.
pub fn keeps_whole_seconds(st: &Stat) -> bool {
    st.ctime.1 == 0 && st.mtime.1 == 0
}

/// What [`Dir::stat`] and [`fstat`] say about a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stat {
    pub kind: Kind,
    /// The permission bits (`0o7777`), without the kind.
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub size: u64,
    pub nlink: u64,
    pub ino: u64,
    pub dev: u64,
    pub rdev: u64,
    /// `(seconds, nanoseconds)` since the Unix epoch.
    pub mtime: (i64, u32),
    /// The inode change time, as `mtime`.
    pub ctime: (i64, u32),
    /// A regular file with fewer blocks than its size needs.
    pub sparse: bool,
}

/// The start of a clone folder's name, followed by the uid; the walk
/// prunes a directory with exactly that form of name ([`is_clone_dir`]),
/// on every system, as a tree may come from a Unix machine.
pub const CLONE_DIR_PREFIX: &str = ".irsync-clones-";

/// Whether a directory's name is that of a clone folder, never listed:
/// [`CLONE_DIR_PREFIX`] and a uid (one or more ASCII digits). Any other
/// name with that start is a user's and is synced.
pub fn is_clone_dir(name: &[u8]) -> bool {
    name.strip_prefix(CLONE_DIR_PREFIX.as_bytes())
        .is_some_and(|uid| !uid.is_empty() && uid.iter().all(u8::is_ascii_digit))
}

/// A file's stat as the change checks compare it: the fields a cached
/// digest must match to be reused (size, times, inode), plus the mode and
/// ids the file is placed with. A change to any of these after the stat
/// is a change to the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Freshness {
    pub size: u64,
    pub mtime: (i64, u32),
    pub ctime: (i64, u32),
    pub inode: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
}

impl Freshness {
    /// The freshness of a stat: `mode` is the whole `st_mode`, the kind's
    /// bits and the permission bits.
    pub fn of_stat(st: &Stat) -> Freshness {
        Freshness {
            size: st.size,
            mtime: st.mtime,
            ctime: st.ctime,
            inode: st.ino,
            mode: mode_of_kind(st.kind) | st.mode,
            uid: st.uid,
            gid: st.gid,
        }
    }
}

/// Whether [`Dir::open_file`] creates the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Create {
    /// Only an existing file is opened.
    No,
    /// Created when missing, opened when there.
    IfMissing,
    /// Created; an existing name is an error ([`Cause::AlreadyThere`]).
    New,
}

/// How [`Dir::open_file`] opens a file. A link at the name is never
/// followed.
#[derive(Clone, Copy, Debug)]
pub struct Open {
    pub read: bool,
    pub write: bool,
    pub create: Create,
    /// Cut an existing file to length 0.
    pub truncate: bool,
    /// Never wait in the open itself: a FIFO planted at the name cannot
    /// block it. No effect on a regular file.
    pub nonblock: bool,
    /// The permission bits of a new file (less the umask).
    pub mode: u32,
}

/// What a symlink points at, for systems that make the two differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    File,
    Dir,
}

#[cfg(test)]
mod daemon_log_dir_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn the_daemon_log_is_in_library_logs_on_a_mac_else_in_the_state_dir() {
        let (home, state) = (Path::new("/h"), Path::new("/h/.local/state/irsync"));
        let want = if Os::CURRENT == Os::MacOs {
            Path::new("/h/Library/Logs/irsync")
        } else {
            state
        };
        assert_eq!(daemon_log_dir(Some(home), state), want);
        // Without a home, always the state directory.
        assert_eq!(daemon_log_dir(None, state), state);
    }
}
