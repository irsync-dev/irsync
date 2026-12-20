//! Which kind of system each side of a session runs on, and what a session
//! does about it. Both sides state their kind in the handshake
//! (`Hello.platform`, `HelloAck.platform`); the rules below decide, from
//! the two, which metadata is applied, compared and sent. Every caller
//! asks these rules; none tests a platform itself. Nearly all adapting is
//! done by the Windows side, and nothing changes between two Unix sides.

use irsync_proto::v1::{file_entry::Kind, FileEntry, PlatformFamily, SourceStat};

use crate::options::Preserve;
use crate::platform::{Platform, Times, Volume};

/// A peer that did not say what it runs on, or said something this build
/// does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnknownFamily;

/// What a daemon answers a `Hello` without a platform.
pub const CLIENT_PLATFORM_UNSAID: &str = "the client did not say its platform";

/// The earliest time a file on NTFS can be given, as `(sec, nsec)` since
/// the Unix epoch: 1601-01-01 and one step of 100 ns. Step 0 itself is
/// what the call that sets a time reads as "leave it alone".
pub const NTFS_MIN: (i64, u32) = (-11_644_473_600, 100);

/// The latest time NTFS holds: `i64::MAX` steps of 100 ns after 1601.
pub const NTFS_MAX: (i64, u32) = (910_692_730_085, 477_580_700);

/// `mtime` as NTFS can hold it: cut to steps of 100 ns, and moved into
/// the range NTFS has.
pub fn clamp_to_ntfs(mtime: (i64, u32)) -> (i64, u32) {
    let cut = (mtime.0, mtime.1 - mtime.1 % 100);
    cut.clamp(NTFS_MIN, NTFS_MAX)
}

/// The earliest time FAT32 and exFAT take in every time zone, as
/// `(sec, nsec)` since the Unix epoch: 1980-01-02. Windows refuses a
/// time before 1980-01-01 in local time.
pub const FAT_MIN: (i64, u32) = (315_619_200, 0);

/// The latest time FAT32 and exFAT take in every time zone: 2107-12-30.
/// Windows refuses a time after 2107-12-31 in local time.
pub const FAT_MAX: (i64, u32) = (4_354_646_400, 0);

/// The latest time irsync sets on FAT32 and exFAT on Unix: 2099-12-30. They
/// hold more, but macOS 26 stores a time from 2100 on as another one, such
/// as 2107 as 1980 (#892).
pub const FAT_UNIX_MAX: (i64, u32) = (4_102_272_000, 0);

/// `mtime` as a volume that keeps times as `times` says stores it: for
/// FAT32 and exFAT moved into the range they take, then rounded as the
/// system rounds it there.
pub fn kept_time(mtime: (i64, u32), times: Times) -> (i64, u32) {
    let max = match times {
        Times::FatUp => FAT_MAX,
        _ => FAT_UNIX_MAX,
    };
    let (sec, nsec) = mtime.clamp(FAT_MIN, max);
    match times {
        Times::Fine => mtime,
        Times::Seconds => (mtime.0, 0),
        Times::FatUp => {
            let sec = sec + i64::from(nsec > 0);
            (sec + sec.rem_euclid(2), 0)
        }
        Times::FatDown => (sec - sec.rem_euclid(2), 0),
        Times::FatHundredths => (sec, nsec - nsec % 10_000_000),
    }
}

/// The two sides of a session. Decisions about which metadata a session
/// applies or sends read `local` from here, not from `Platform::CURRENT`,
/// so a test can pretend to be the other platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Families {
    pub local: Platform,
    pub peer: Platform,
    /// What the root check found about this side's volume. Only the
    /// receiver sets it ([`Families::on`]): it is where times are kept.
    pub volume: Volume,
    /// `--modify-window`, in seconds ([`Families::with_modify_window`]):
    /// two times whose whole seconds differ by no more than this are the
    /// same. 0: compared at [`Families::mtime_grain`].
    pub modify_window: u32,
}

impl Families {
    /// The families of a session whose peer said `peer`. An unspecified or
    /// unknown value is an error: peers of the same protocol version
    /// always say.
    pub fn from_wire(local: Platform, peer: PlatformFamily) -> Result<Families, UnknownFamily> {
        let peer = platform_of(peer).ok_or(UnknownFamily)?;
        Ok(Families {
            local,
            peer,
            volume: Volume::default(),
            modify_window: 0,
        })
    }

    /// Both sides of kind `p`.
    pub fn both(p: Platform) -> Families {
        Families {
            local: p,
            peer: p,
            volume: Volume::default(),
            modify_window: 0,
        }
    }

    /// These families, with this side's tree on `volume`.
    pub fn on(self, volume: Volume) -> Families {
        match volume.times {
            Times::Fine => {}
            Times::Seconds => tracing::info!(
                "this side's volume keeps times in whole seconds: mtimes are compared to the second"
            ),
            Times::FatUp | Times::FatDown | Times::FatHundredths => tracing::info!(
                times = ?volume.times,
                "this side's volume is FAT or exFAT: mtimes are rounded as it keeps them, and it holds no links, modes or owners"
            ),
        }
        Families { volume, ..self }
    }

    /// These families, comparing times with rsync's `--modify-window` of
    /// `secs` seconds (see [`Families::same_mtime`]).
    pub fn with_modify_window(self, secs: u32) -> Families {
        Families {
            modify_window: secs,
            ..self
        }
    }

    /// Whether the two sides run on different kinds of system.
    pub fn mixed(self) -> bool {
        self.local != self.peer
    }

    /// Whether owners and groups may be applied or sent at all in this
    /// session: only between two Unix sides. Windows has none to send, and
    /// a Unix receiver running as root would make every file root's.
    pub fn owners(self) -> bool {
        self.local == Platform::Unix && self.peer == Platform::Unix
    }

    /// Whether this side applies and compares permission modes (`-p`):
    /// not on Windows, which has none.
    pub fn modes(self) -> bool {
        self.local.has_modes()
    }

    /// Whether this side makes FIFOs and device nodes (`-D`): not on
    /// Windows, which has none. They are skipped there, with one warning.
    pub fn specials(self) -> bool {
        self.local == Platform::Unix
    }

    /// Whether a link made on this side must say if it points at a file
    /// or a directory (Windows), which the protocol does not carry.
    pub fn link_kinds(self) -> bool {
        self.local == Platform::Windows
    }

    /// The permission bits a Windows sender reports for an entry of `kind`.
    pub fn sent_mode(kind: Kind) -> u32 {
        match kind {
            Kind::Directory => 0o755,
            Kind::Symlink => 0o777,
            _ => 0o644,
        }
    }

    /// The grain at which this session compares and stores mtimes, in
    /// nanoseconds: a whole second on a volume that keeps no less
    /// ([`Times::Seconds`]); else NTFS keeps steps of 100 ns, so
    /// with a Windows side a time that differs below that is the same time.
    pub fn mtime_grain(self) -> u32 {
        if self.volume.times == Times::Seconds {
            1_000_000_000
        } else if self.local == Platform::Windows || self.peer == Platform::Windows {
            100
        } else {
            1
        }
    }

    /// Whether `a` is later than `b` at [`Families::mtime_grain`] (what
    /// `--update` asks of a destination).
    /// With a `--modify-window`, `a` must be later by more than the window,
    /// in whole seconds, as in rsync.
    pub fn later_mtime(self, a: (i64, u32), b: (i64, u32)) -> bool {
        if self.modify_window > 0 {
            return a.0.saturating_sub(b.0) > i64::from(self.modify_window);
        }
        let g = self.mtime_grain();
        (a.0, a.1 / g) > (b.0, b.1 / g)
    }

    /// Whether `a` and `b` are the same time at [`Families::mtime_grain`].
    /// With a `--modify-window`, they are the same when their whole seconds
    /// differ by no more than the window, as in rsync: the parts of a
    /// second are not looked at.
    pub fn same_mtime(self, a: (i64, u32), b: (i64, u32)) -> bool {
        if self.modify_window > 0 {
            return a.0.abs_diff(b.0) <= u64::from(self.modify_window);
        }
        let g = self.mtime_grain();
        a.0 == b.0 && a.1 / g == b.1 / g
    }

    /// A peer's mtime as this side keeps it: on Windows as NTFS can hold it
    /// ([`clamp_to_ntfs`]), then, on every system, as this side's volume
    /// stores it ([`kept_time`]). So a time just set compares equal to the
    /// peer's on the next run.
    pub fn mtime_in(self, mtime: (i64, u32)) -> (i64, u32) {
        let mtime = match self.local {
            Platform::Windows => clamp_to_ntfs(mtime),
            Platform::Unix => mtime,
        };
        kept_time(mtime, self.volume.times)
    }

    /// A symlink target as the local side must write it, from the peer's:
    /// a Windows side turns a relative Unix target's `/` into `\`.
    pub fn target_in(self, target: &[u8]) -> Vec<u8> {
        if self.mixed() && self.local == Platform::Windows && relative_on(self.peer, target) {
            swap(target, b'/', b'\\')
        } else {
            target.to_vec()
        }
    }

    /// A symlink target as the peer must get it, from the local one: a
    /// Windows side turns a relative target's `\` into `/` for Unix.
    pub fn target_out(self, target: &[u8]) -> Vec<u8> {
        if self.mixed() && self.local == Platform::Windows && relative_on(self.local, target) {
            swap(target, b'\\', b'/')
        } else {
            target.to_vec()
        }
    }

    /// What of `p` this session can keep: modes, owners and special files
    /// only where the rules above allow them, and modes and owners only on
    /// a volume that holds them ([`Volume::no_perms`]). The receiver plans and
    /// applies with this, whatever `-p`, `-o`, `-g` and `-D` asked.
    pub fn preserve(self, p: Preserve) -> Preserve {
        Preserve {
            perms: p.perms && self.modes() && !self.volume.no_perms,
            owner: p.owner && self.owners() && !self.volume.no_perms,
            group: p.group && self.owners() && !self.volume.no_perms,
            devices: p.devices && self.specials(),
            specials: p.specials && self.specials(),
            ..p
        }
    }

    /// A peer's listing entry as this side keeps it: its mtime as this
    /// side can hold it, a symlink's target as this side writes it.
    pub fn entry_in(self, e: &mut FileEntry) {
        (e.mtime_sec, e.mtime_nsec) = self.mtime_in((e.mtime_sec, e.mtime_nsec));
        if e.kind() == Kind::Symlink {
            e.link_target = self.target_in(&e.link_target);
        }
    }

    /// A listing entry of this side as the peer gets it. A Windows side
    /// reports the fixed modes ([`Families::sent_mode`]) and no sparse
    /// files; no owner or group is sent unless both sides are Unix; a
    /// symlink's target goes as the peer writes it.
    pub fn entry_out(self, e: &mut FileEntry) {
        if !self.modes() {
            e.mode = (e.mode & KIND_BITS) | Families::sent_mode(e.kind());
            e.sparse = false;
        }
        if !self.owners() {
            (e.uid, e.gid) = (0, 0);
            e.user.clear();
            e.group.clear();
        }
        if e.kind() == Kind::Symlink {
            e.link_target = self.target_out(&e.link_target);
        }
    }

    /// The stat a regular file was hashed under as the peer gets it with
    /// the chunk list, as [`Families::entry_out`] reports the entry.
    pub fn stat_out(self, s: &mut SourceStat) {
        if !self.modes() {
            s.mode = (s.mode & KIND_BITS) | Families::sent_mode(Kind::Regular);
        }
        if !self.owners() {
            (s.uid, s.gid) = (0, 0);
        }
    }
}

/// The kind bits of a whole `st_mode` (`S_IFMT`).
const KIND_BITS: u32 = 0o170000;

/// Whether `target` is relative as a system of kind `p` reads it: on Unix
/// it does not start with `/`; on Windows not with `\`, `/` or a drive
/// letter and `:`.
fn relative_on(p: Platform, target: &[u8]) -> bool {
    match p {
        Platform::Unix => !target.starts_with(b"/"),
        Platform::Windows => {
            let drive = target.len() >= 2 && target[0].is_ascii_alphabetic() && target[1] == b':';
            !(target.starts_with(b"\\") || target.starts_with(b"/") || drive)
        }
    }
}

/// `bytes` with every `from` turned into `to`.
fn swap(bytes: &[u8], from: u8, to: u8) -> Vec<u8> {
    bytes
        .iter()
        .map(|&b| if b == from { to } else { b })
        .collect()
}

/// The platform a wire value names; `None` for an unspecified one.
pub fn platform_of(f: PlatformFamily) -> Option<Platform> {
    match f {
        PlatformFamily::Unix => Some(Platform::Unix),
        PlatformFamily::Windows => Some(Platform::Windows),
        PlatformFamily::Unspecified => None,
    }
}

/// What a side of kind `p` says on the wire.
pub fn wire(p: Platform) -> PlatformFamily {
    match p {
        Platform::Unix => PlatformFamily::Unix,
        Platform::Windows => PlatformFamily::Windows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absent_family_is_refused() {
        for local in [Platform::Unix, Platform::Windows] {
            assert_eq!(
                Families::from_wire(local, PlatformFamily::Unspecified),
                Err(UnknownFamily)
            );
        }
    }

    #[test]
    fn mixed_only_when_the_two_differ() {
        let f = |l, p| Families::from_wire(l, p).unwrap();
        assert!(!f(Platform::Unix, PlatformFamily::Unix).mixed());
        assert!(!f(Platform::Windows, PlatformFamily::Windows).mixed());
        assert!(f(Platform::Unix, PlatformFamily::Windows).mixed());
        assert!(f(Platform::Windows, PlatformFamily::Unix).mixed());
    }

    #[test]
    fn platform_of_inverts_wire() {
        for p in [Platform::Unix, Platform::Windows] {
            assert_eq!(platform_of(wire(p)), Some(p));
        }
        assert_eq!(platform_of(PlatformFamily::Unspecified), None);
    }

    const U: Platform = Platform::Unix;
    const W: Platform = Platform::Windows;

    fn of(local: Platform, peer: Platform) -> Families {
        Families::both(local).with_peer(peer)
    }

    impl Families {
        fn with_peer(self, peer: Platform) -> Families {
            Families { peer, ..self }
        }
    }

    #[test]
    fn owners_only_between_two_unix_sides() {
        assert!(of(U, U).owners());
        assert!(!of(U, W).owners());
        assert!(!of(W, U).owners());
        assert!(!of(W, W).owners());
        // Modes and special files follow this side alone.
        assert!(of(U, W).modes() && of(U, W).specials());
        assert!(!of(W, U).modes() && !of(W, W).specials());
    }

    #[test]
    fn grain() {
        assert_eq!(of(U, U).mtime_grain(), 1);
        for f in [of(U, W), of(W, U), of(W, W)] {
            assert_eq!(f.mtime_grain(), 100, "{f:?}");
        }
        assert!(of(U, W).same_mtime((5, 123_456_789), (5, 123_456_700)));
        assert!(!of(U, U).same_mtime((5, 123_456_789), (5, 123_456_700)));
        assert!(!of(U, W).same_mtime((5, 123_456_799), (5, 123_456_800)));
        assert!(of(U, U).later_mtime((5, 123_456_789), (5, 123_456_700)));
        assert!(!of(U, W).later_mtime((5, 123_456_789), (5, 123_456_700)));
        assert!(of(W, U).later_mtime((6, 0), (5, 999_999_999)));
    }

    #[test]
    fn targets() {
        let wu = of(W, U);
        assert_eq!(wu.target_in(b"../a/b"), b"..\\a\\b");
        assert_eq!(wu.target_in(b"/abs/x"), b"/abs/x");
        assert_eq!(wu.target_out(b"..\\a\\b"), b"../a/b");
        assert_eq!(wu.target_out(b"C:\\x"), b"C:\\x");
        assert_eq!(wu.target_out(b"\\x\\y"), b"\\x\\y");
        assert_eq!(wu.target_out(b"/x\\y"), b"/x\\y");
        for f in [of(U, W), of(U, U), of(W, W)] {
            for t in [&b"../a/b"[..], b"..\\a\\b", b"/abs/x", b"C:\\x"] {
                assert_eq!(f.target_in(t), t, "{f:?}");
                assert_eq!(f.target_out(t), t, "{f:?}");
            }
        }
    }

    #[test]
    fn clamp() {
        assert_eq!(clamp_to_ntfs((-20_000_000_000, 0)), NTFS_MIN);
        assert_eq!(clamp_to_ntfs((0, 123_456_789)), (0, 123_456_700));
        assert_eq!(clamp_to_ntfs(NTFS_MIN), NTFS_MIN);
        assert_eq!(clamp_to_ntfs((i64::MAX, 999_999_999)), NTFS_MAX);
        // Only a Windows side takes in times as NTFS holds them.
        assert_eq!(of(W, U).mtime_in((-20_000_000_000, 7)), NTFS_MIN);
        assert_eq!(
            of(U, W).mtime_in((-20_000_000_000, 7)),
            (-20_000_000_000, 7)
        );
    }

    /// FAT32 and exFAT keep a time rounded up to an even second, from 1980
    /// to 2107, on Windows: a receiver on such a volume takes in times so.
    #[test]
    fn fat_times_on_windows() {
        let fat_time = |t| kept_time(t, Times::FatUp);
        assert_eq!(fat_time((1_500_000_000, 0)), (1_500_000_000, 0));
        assert_eq!(fat_time((1_500_000_000, 1)), (1_500_000_002, 0));
        assert_eq!(fat_time((1_500_000_001, 0)), (1_500_000_002, 0));
        assert_eq!(fat_time((1_500_000_001, 999_999_999)), (1_500_000_002, 0));
        assert_eq!(fat_time((0, 0)), FAT_MIN);
        assert_eq!(fat_time((-20_000_000_000, 0)), FAT_MIN);
        assert_eq!(fat_time((i64::MAX, 0)), FAT_MAX);
        let fat = Volume::fat(Times::FatUp);
        assert_eq!(of(W, U).on(fat).mtime_in((1, 5)), FAT_MIN);
        // 100 ns steps first, as NTFS: 50 ns past a second is that second.
        assert_eq!(
            of(W, W).on(fat).mtime_in((1_500_000_000, 50)),
            (1_500_000_000, 0)
        );
        assert_eq!(
            of(W, U).on(fat).mtime_in((1_500_000_000, 150)),
            (1_500_000_002, 0)
        );
        assert_eq!(of(W, U).mtime_in((1, 5)), (1, 0));
    }

    /// On Unix FAT keeps a time rounded down to an even second, and exFAT
    /// to 10 ms, each from 1980 to 2099. A time taken in so is stored as it
    /// is, so the next run finds it unchanged (#892).
    #[test]
    fn fat_times_on_unix() {
        let s = 1_500_000_000;
        for (times, sent, kept) in [
            (Times::FatDown, (s, 0), (s, 0)),
            (Times::FatDown, (s, 999_999_999), (s, 0)),
            (Times::FatDown, (s + 1, 0), (s, 0)),
            (Times::FatDown, (s + 1, 999_999_999), (s, 0)),
            (Times::FatDown, (-5, 7), FAT_MIN),
            (Times::FatDown, (i64::MAX, 7), FAT_UNIX_MAX),
            (Times::FatHundredths, (s, 9_999_999), (s, 0)),
            (Times::FatHundredths, (s, 123_456_789), (s, 120_000_000)),
            (
                Times::FatHundredths,
                (s + 1, 999_999_999),
                (s + 1, 990_000_000),
            ),
            (Times::FatHundredths, (-5, 7), FAT_MIN),
            (Times::FatHundredths, (i64::MAX, 7), FAT_UNIX_MAX),
        ] {
            for f in [of(U, U), of(U, W)] {
                let f = f.on(Volume::fat(times));
                assert_eq!(f.mtime_in(sent), kept, "{times:?} {sent:?}");
                assert_eq!(f.mtime_in(kept), kept, "{times:?} {kept:?}");
            }
        }
    }

    /// Modes and owners are neither compared nor set on FAT and exFAT,
    /// which hold none; times are.
    #[test]
    fn fat_keeps_no_modes_or_owners() {
        let all = Preserve {
            perms: true,
            owner: true,
            group: true,
            times: true,
            ..Preserve::default()
        };
        let p = of(U, U).on(Volume::fat(Times::FatDown)).preserve(all);
        assert!(!p.perms && !p.owner && !p.group && p.times);
    }

    /// A Unix receiver on a volume that keeps whole seconds (ext4 made
    /// with 128-byte inodes) takes in a time without its part of a second,
    /// as the kernel stores it, and compares times to the second (#873).
    #[test]
    fn whole_seconds() {
        let whole = Volume {
            times: Times::Seconds,
            ..Volume::default()
        };
        for f in [of(U, U), of(U, W)] {
            let f = f.on(whole);
            assert_eq!(f.mtime_in((1_500_000_000, 999_999_999)), (1_500_000_000, 0));
            assert_eq!(f.mtime_in((1_500_000_000, 0)), (1_500_000_000, 0));
            // Before 1970 too: the seconds stay, the part after them goes.
            assert_eq!(f.mtime_in((-5, 7)), (-5, 0));
            assert_eq!(f.mtime_grain(), 1_000_000_000);
            assert!(f.same_mtime((5, 123_456_789), (5, 0)));
            assert!(!f.same_mtime((5, 999_999_999), (6, 0)));
            assert!(!f.later_mtime((5, 999_999_999), (5, 0)));
            assert!(f.later_mtime((6, 0), (5, 999_999_999)));
        }
        // On another volume, nothing changes.
        assert_eq!(of(U, U).mtime_in((5, 7)), (5, 7));
        assert!(!of(U, U).same_mtime((5, 7), (5, 0)));
    }

    /// The second run after a sync to a whole-second volume finds nothing
    /// to do: the time the receiver set, read back, is the sender's at
    /// the session's grain.
    #[test]
    fn a_time_set_on_a_whole_second_volume_matches_the_next_run() {
        let f = of(U, U).on(Volume {
            times: Times::Seconds,
            ..Volume::default()
        });
        let sent = (1_700_000_000, 123_456_789);
        let set = f.mtime_in(sent);
        // What the kernel keeps of it: the seconds.
        let read_back = (set.0, 0);
        assert!(f.same_mtime(f.mtime_in(sent), read_back));
        assert!(f.same_mtime(sent, read_back));
    }

    /// `--modify-window=N` compares whole seconds, as rsync does: equal
    /// within N, later by more than N (#891).
    #[test]
    fn modify_window() {
        for f in [of(U, U), of(U, W), of(W, U)] {
            let w1 = f.with_modify_window(1);
            assert!(w1.same_mtime((5, 0), (6, 999_999_999)));
            assert!(w1.same_mtime((6, 0), (5, 0)));
            assert!(!w1.same_mtime((5, 999_999_999), (7, 0)));
            assert!(!w1.later_mtime((6, 0), (5, 0)));
            assert!(w1.later_mtime((7, 0), (5, 999_999_999)));
            assert!(!w1.later_mtime((5, 0), (7, 0)));
            let w2 = f.with_modify_window(2);
            assert!(w2.same_mtime((5, 999_999_999), (7, 0)));
            // Far apart, no overflow.
            assert!(!w2.same_mtime((i64::MIN, 0), (i64::MAX, 0)));
            assert!(w2.later_mtime((i64::MAX, 0), (i64::MIN, 0)));
            assert!(!w2.later_mtime((i64::MIN, 0), (i64::MAX, 0)));
        }
        // 0 leaves the grain in charge.
        assert!(!of(U, U).with_modify_window(0).same_mtime((5, 1), (5, 0)));
    }

    #[test]
    fn a_windows_sender_reports_fixed_modes_and_no_owner() {
        use irsync_proto::v1::file_entry::Kind;
        assert_eq!(Families::sent_mode(Kind::Regular), 0o644);
        assert_eq!(Families::sent_mode(Kind::Directory), 0o755);
        assert_eq!(Families::sent_mode(Kind::Symlink), 0o777);
        let entry = |kind: Kind, mode: u32| FileEntry {
            kind: kind as i32,
            mode,
            uid: 1234,
            gid: 99,
            sparse: true,
            user: "u".into(),
            group: "g".into(),
            link_target: b"..\\t".to_vec(),
            ..FileEntry::default()
        };
        let mut e = entry(Kind::Directory, 0o040700);
        of(W, U).entry_out(&mut e);
        assert_eq!((e.mode, e.uid, e.gid, e.sparse), (0o040755, 0, 0, false));
        assert_eq!((e.user.as_str(), e.group.as_str()), ("", ""));
        let mut l = entry(Kind::Symlink, 0o120000);
        of(W, U).entry_out(&mut l);
        assert_eq!((l.mode, l.link_target.as_slice()), (0o120777, &b"../t"[..]));
        // Unix to Unix: nothing changes.
        let mut same = entry(Kind::Regular, 0o100600);
        of(U, U).entry_out(&mut same);
        assert_eq!(same, entry(Kind::Regular, 0o100600));
        // Unix to Windows: the owner is not sent; the rest is.
        let mut to_w = entry(Kind::Regular, 0o100600);
        of(U, W).entry_out(&mut to_w);
        assert_eq!((to_w.mode, to_w.uid, to_w.gid), (0o100600, 0, 0));
        assert!(to_w.sparse);
    }

    #[test]
    fn preserve_keeps_what_the_two_sides_can_hold() {
        use crate::options::Preserve;
        let all = Preserve {
            perms: true,
            owner: true,
            group: true,
            devices: true,
            specials: true,
            times: true,
            ..Preserve::default()
        };
        assert_eq!(of(U, U).preserve(all), all);
        let mixed = of(U, W).preserve(all);
        assert!(!mixed.owner && !mixed.group);
        assert!(mixed.perms && mixed.devices && mixed.specials && mixed.times);
        let windows = of(W, W).preserve(all);
        assert!(!windows.perms && !windows.owner && !windows.group);
        assert!(!windows.devices && !windows.specials && windows.times);
    }

    #[test]
    fn the_wire_value_names_the_platform_back() {
        for p in [Platform::Unix, Platform::Windows] {
            assert_eq!(Families::from_wire(p, wire(p)).unwrap().peer, p);
        }
    }
}
