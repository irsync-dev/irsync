//! irsync and `fileset` each list the folders Windows keeps for itself at
//! the top of a volume (`System Volume Information`, `$RECYCLE.BIN`), and
//! each walk leaves its list out. The two must agree: with a name in one
//! list only, `fileset` would record a folder irsync never syncs, or miss
//! one it does, and a synced tree would not match its manifest.
//!
//! Only on Windows: `fileset`'s Unix list holds macOS names irsync syncs
//! like any other, on purpose.
#![cfg(windows)]

use fileset::platform as fileset_list;
use irsync_engine::platform as irsync_list;

/// `names` in upper case, sorted: both sides match without regard to
/// ASCII case.
fn folded(names: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = names.iter().map(|n| n.to_ascii_uppercase()).collect();
    v.sort();
    v
}

#[test]
fn irsync_and_fileset_keep_the_same_system_folders() {
    assert_eq!(
        folded(irsync_list::BUILTIN_EXCLUDES),
        folded(fileset_list::BUILTIN_EXCLUDES),
        "irsync-platform's BUILTIN_EXCLUDES (left) and fileset's (right) differ: change both"
    );
    assert!(!irsync_list::BUILTIN_EXCLUDES.is_empty());
    // Each side's check takes the other's names, in any case.
    for name in fileset_list::BUILTIN_EXCLUDES {
        for n in [name.to_string(), name.to_lowercase(), name.to_uppercase()] {
            assert!(irsync_list::is_builtin_exclude(n.as_bytes()), "irsync: {n}");
        }
    }
    for name in irsync_list::BUILTIN_EXCLUDES {
        for n in [name.to_string(), name.to_lowercase(), name.to_uppercase()] {
            assert!(
                fileset_list::is_builtin_exclude(n.as_bytes()),
                "fileset: {n}"
            );
        }
    }
}
