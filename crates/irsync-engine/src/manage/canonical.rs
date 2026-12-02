//! The canonical form of the grant lists in a config message, and the
//! editing of those lists. Saving a config canonicalizes its grants, so
//! this sits with the config lock, below the grant commands.

use crate::config::clients::Clients;
use crate::identity::parse_endpoint_id;
use irsync_proto::config as pb;
use std::collections::BTreeMap;

/// The grant lists of one export, `rw` and `ro`, with their `*_set`
/// flags and the export's key comments.
pub struct Lists<'a> {
    pub rw: &'a mut Vec<pb::Entry>,
    rw_set: &'a mut bool,
    pub ro: &'a mut Vec<pb::Entry>,
    ro_set: &'a mut bool,
    key_comments: &'a mut BTreeMap<String, pb::Comment>,
}

impl<'a> Lists<'a> {
    pub fn of_export(e: &'a mut pb::Export) -> Self {
        Lists {
            rw: &mut e.rw,
            rw_set: &mut e.rw_set,
            ro: &mut e.ro,
            ro_set: &mut e.ro_set,
            key_comments: &mut e.key_comments,
        }
    }

    pub fn list(&mut self, ro: bool) -> &mut Vec<pb::Entry> {
        if ro {
            self.ro
        } else {
            self.rw
        }
    }

    /// Adds `entry` to `ro` or `rw`, last, and marks that list as set.
    pub fn push(&mut self, ro: bool, entry: pb::Entry) {
        let set = if ro {
            &mut *self.ro_set
        } else {
            &mut *self.rw_set
        };
        *set = true;
        self.list(ro).push(entry);
    }

    /// Removes entry `i` of `ro` or `rw`. Only the rest of its own line
    /// leaves with it: the comment lines above it stay in the file, in
    /// front of the next entry, else after the one before, else above the
    /// key.
    pub fn drop_at(&mut self, ro: bool, i: usize) {
        let list = self.list(ro);
        let above = match list.remove(i).comment {
            Some(c) => c.above,
            None => return,
        };
        if above.is_empty() {
            return;
        }
        let list = self.list(ro);
        if let Some(next) = list.get_mut(i) {
            let c = next.comment.get_or_insert_with(Default::default);
            c.above.splice(0..0, above);
        } else if let Some(prev) = i.checked_sub(1).and_then(|p| list.get_mut(p)) {
            prev.comment
                .get_or_insert_with(Default::default)
                .above
                .extend(above);
        } else {
            let key = if ro { "ro" } else { "rw" };
            self.key_comments
                .entry(key.to_string())
                .or_default()
                .above
                .extend(above);
        }
    }

    /// Removes the entries of `ro` or `rw` for which `pred` holds, as
    /// `drop_at` does; the count.
    pub fn remove_where_in(&mut self, ro: bool, pred: &dyn Fn(&str) -> bool) -> usize {
        let mut n = 0;
        let mut i = 0;
        while i < self.list(ro).len() {
            if pred(&self.list(ro)[i].value) {
                self.drop_at(ro, i);
                n += 1;
            } else {
                i += 1;
            }
        }
        n
    }

    /// Removes the entries of both lists for which `pred` holds; the count.
    pub fn remove_where(&mut self, pred: &dyn Fn(&str) -> bool) -> usize {
        self.remove_where_in(false, pred) + self.remove_where_in(true, pred)
    }
}

/// The grant lists of every export, read-only, each with the name
/// `lists_naming` reports it by and its `rw` and `ro` lists.
pub fn grant_lists(msg: &pb::Config) -> Vec<(String, [&Vec<pb::Entry>; 2])> {
    msg.exports
        .iter()
        .map(|e| (format!("exports.{}", e.name), [&e.rw, &e.ro]))
        .collect()
}

/// The grant lists of every export, for editing.
pub fn grant_lists_mut(msg: &mut pb::Config) -> Vec<Lists<'_>> {
    msg.exports.iter_mut().map(Lists::of_export).collect()
}

/// Writes every grant entry in its canonical form: an EndpointId that
/// `clients` has a name for becomes that name (the first in
/// lexicographic order when there are several). An entry that is already
/// a name, an id without a name and text that names nobody are left
/// alone. Then, per table, an entry named twice in one list keeps its
/// first place, and an entry in both `rw` and `ro` leaves `ro`: `rw` wins
/// when the file is read, so nobody's access changes.
///
/// Covers every export. An entry keeps its
/// comments; a removed one takes only the rest of its line along. True when the message
/// changed; a second run changes nothing.
pub fn canonicalize(msg: &mut pb::Config, clients: &Clients) -> bool {
    let mut changed = false;
    for mut lists in grant_lists_mut(msg) {
        // What this table already names, `rw` before `ro`.
        let mut seen: Vec<String> = Vec::new();
        for ro in [false, true] {
            let mut i = 0;
            while i < lists.list(ro).len() {
                let text = &lists.list(ro)[i].value;
                let named = parse_endpoint_id(text)
                    .ok()
                    .and_then(|id| clients.name_of(&id));
                let name = named.unwrap_or(text).to_string();
                if seen.contains(&name) {
                    lists.drop_at(ro, i);
                    changed = true;
                    continue;
                }
                if named.is_some() {
                    lists.list(ro)[i].value = name.clone();
                    changed = true;
                }
                seen.push(name);
                i += 1;
            }
        }
    }
    changed
}
