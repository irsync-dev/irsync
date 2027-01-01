//! A session as the index stores it, and the index scope a session uses.

use std::collections::BTreeSet;

use irsync_proto::index::v1::{PlanEntry, SessionPlan, SessionProgress};
use prost::Message;

use crate::fs::paths::RelPath;
use crate::index::{IndexHandle, SessionRow};

/// A session as persisted in the index: plan and progress are protobuf
/// messages (`crates/irsync-proto/proto/irsync/v1/session.proto`) stored as opaque blobs.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRecord {
    pub id: [u8; 16],
    pub key: Vec<u8>,
    pub plan: SessionPlan,
    pub progress: SessionProgress,
    pub created_at: i64,
    pub updated_at: i64,
}

impl SessionRecord {
    /// The whole session as a row: the plan's entries in rows of their own.
    pub fn to_row(&self) -> SessionRow {
        self.row(self.plan.entries.iter().enumerate())
    }

    /// The session as a row with only the plan entries at `positions`, for
    /// [`Index::update_session`](crate::index::Index::update_session).
    pub fn to_row_with(&self, positions: &BTreeSet<usize>) -> SessionRow {
        self.row(
            positions
                .iter()
                .filter_map(|&i| self.plan.entries.get(i).map(|e| (i, e))),
        )
    }

    fn row<'a>(&self, entries: impl Iterator<Item = (usize, &'a PlanEntry)>) -> SessionRow {
        SessionRow {
            id: self.id,
            key: self.key.clone(),
            plan: self.plan_head().encode_to_vec(),
            progress: self.progress.encode_to_vec(),
            created_at: self.created_at,
            updated_at: self.updated_at,
            owner: self.plan.owner.clone(),
            entries: entries
                .map(|(i, e)| (i as u64, e.encode_to_vec()))
                .collect(),
        }
    }

    /// The plan without its entries. Every field is named, so a field added
    /// to the plan has to be placed here or in the entries.
    fn plan_head(&self) -> SessionPlan {
        let SessionPlan {
            entries: _,
            plan_complete,
            dirs,
            errors,
            skipped,
            peer_listing_incomplete,
            owner,
            listed,
            created,
            skipped_before,
            peer_gaps,
        } = &self.plan;
        SessionPlan {
            entries: Vec::new(),
            plan_complete: *plan_complete,
            dirs: dirs.clone(),
            errors: errors.clone(),
            skipped: *skipped,
            peer_listing_incomplete: *peer_listing_incomplete,
            owner: owner.clone(),
            listed: *listed,
            created: *created,
            skipped_before: *skipped_before,
            peer_gaps: peer_gaps.clone(),
        }
    }

    pub fn from_row(row: &SessionRow) -> Result<SessionRecord, prost::DecodeError> {
        Ok(SessionRecord {
            id: row.id,
            key: row.key.clone(),
            plan: {
                // A row stored by an older irsync has its entries in `plan`.
                let mut plan = SessionPlan::decode(&row.plan[..])?;
                for (_, e) in &row.entries {
                    plan.entries.push(PlanEntry::decode(&e[..])?);
                }
                plan
            },
            progress: SessionProgress::decode(&row.progress[..])?,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

/// The index a session uses, and where the session root sits below the root
/// the index was opened for. Index rows are always relative to that index
/// root (the export root on the daemon), so `key` maps session-relative paths
/// to index keys.
#[derive(Clone)]
pub struct IndexScope {
    pub handle: IndexHandle,
    pub prefix: RelPath,
}

impl IndexScope {
    pub fn new(handle: IndexHandle, prefix: RelPath) -> IndexScope {
        IndexScope { handle, prefix }
    }

    /// The index key for a session-relative path.
    pub fn key(&self, rel: &RelPath) -> RelPath {
        join_rel(&self.prefix, rel)
    }
}

/// `a/b` for two canonical relative paths (either may be the root).
pub(super) fn join_rel(a: &RelPath, b: &RelPath) -> RelPath {
    match (a.as_bytes(), b.as_bytes()) {
        ([], _) => b.clone(),
        (_, []) => a.clone(),
        (x, y) => {
            let mut v = x.to_vec();
            v.push(b'/');
            v.extend_from_slice(y);
            RelPath::new(&v).expect("joining canonical paths stays canonical")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_scope_maps_session_paths_to_index_keys() {
        let (state, top) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ix = crate::index::Index::open(state.path(), top.path())
            .unwrap()
            .into_handle();
        let r = |s: &[u8]| RelPath::new(s).unwrap();
        let s = IndexScope::new(ix.clone(), r(b"sub/d"));
        assert_eq!(s.key(&r(b"f")), r(b"sub/d/f"));
        assert_eq!(s.key(&RelPath::root()), r(b"sub/d"));
        let root = IndexScope::new(ix, RelPath::root());
        assert_eq!(root.key(&r(b"f")), r(b"f"));
    }

    #[test]
    fn session_record_roundtrips_through_row() {
        use irsync_proto::index::v1::PlanEntry;
        use irsync_proto::v1::plan_item::Action;
        let rec = SessionRecord {
            id: [7; 16],
            key: vec![1, 2, 3],
            plan: SessionPlan {
                entries: vec![PlanEntry {
                    file_id: 1,
                    path: b"a/\xff".to_vec(),
                    action: Action::Delta as i32,
                    entry: None,
                    append_from: 0,
                    created: true,
                }],
                plan_complete: true,
                owner: vec![4; 32],
                ..SessionPlan::default()
            },
            progress: SessionProgress {
                done_file_ids: vec![1],
                bytes_transferred: 9,
                deleted_count: 3,
                created: 2,
                placed: vec![irsync_proto::index::v1::PlacedStat {
                    path: b"a".to_vec(),
                    stat: Some(irsync_proto::v1::SourceStat {
                        size: 5,
                        ctime_sec: 6,
                        inode: 7,
                        ..Default::default()
                    }),
                }],
                counted: Some(irsync_proto::v1::SessionCounts {
                    skipped: 4,
                    ..Default::default()
                }),
                transferred: 8,
            },
            created_at: 1,
            updated_at: 2,
        };
        assert_eq!(SessionRecord::from_row(&rec.to_row()).unwrap(), rec);
    }

    fn three_entries() -> SessionRecord {
        use irsync_proto::index::v1::PlanEntry;
        SessionRecord {
            id: [7; 16],
            key: vec![1],
            plan: SessionPlan {
                entries: (1..=3)
                    .map(|i| PlanEntry {
                        file_id: i,
                        path: format!("f{i}").into_bytes(),
                        ..PlanEntry::default()
                    })
                    .collect(),
                plan_complete: true,
                ..SessionPlan::default()
            },
            progress: SessionProgress::default(),
            created_at: 1,
            updated_at: 2,
        }
    }

    /// The plan's entries go in rows of their own, each by its position,
    /// and a row for an update carries only the entries asked for.
    #[test]
    fn a_row_keeps_the_plan_entries_apart_and_only_those_asked_for() {
        let rec = three_entries();
        let row = rec.to_row();
        let head = SessionPlan::decode(&row.plan[..]).unwrap();
        assert!(head.entries.is_empty());
        assert!(head.plan_complete);
        let at: Vec<u64> = row.entries.iter().map(|(p, _)| *p).collect();
        assert_eq!(at, [0, 1, 2]);
        let some = rec.to_row_with(&std::collections::BTreeSet::from([1]));
        assert_eq!(some.entries, [(1, rec.plan.entries[1].encode_to_vec())]);
        assert_eq!(some.plan, row.plan);
        assert_eq!(some.progress, row.progress);
    }

    /// A row stored with the entries inside the plan, as irsync stored
    /// them before, reads back the same.
    #[test]
    fn a_row_with_the_entries_inside_the_plan_reads_back() {
        let rec = three_entries();
        let row = SessionRow {
            plan: rec.plan.encode_to_vec(),
            entries: vec![],
            ..rec.to_row()
        };
        assert_eq!(SessionRecord::from_row(&row).unwrap(), rec);
    }
}
