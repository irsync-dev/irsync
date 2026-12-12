//! The index files in the state directory, read without changing them.

use std::path::Path;

use irsync_engine::index::{inspect_file, Index, MetaValue};

use super::{Private, INDEX_BUSY};
use crate::program::show::node::Node;

/// The group for the index directory `dir`: each `.sqlite` file in it, by
/// name. A file of this build's schema is opened read-only and counted;
/// one of another schema gets its name and size only.
pub(super) fn group(dir: &Path, p: &mut Private) -> Node {
    let n = Node::map().with("dir", Node::path(dir));
    if dir.as_os_str().is_empty() {
        return n.with("files", Node::List(Vec::new()));
    }
    let mut names: Vec<_> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "sqlite"))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            return n
                .with("files", Node::List(Vec::new()))
                .with("error", e.to_string())
        }
    };
    names.sort();
    n.with(
        "files",
        Node::List(names.iter().map(|f| file(f, p)).collect()),
    )
}

/// The hash part and the schema version of an index file's name:
/// `HASH.vN.sqlite`, or `HASH.sqlite` for version 1.
fn parse_name(name: &str) -> (&str, i64) {
    let stem = name.strip_suffix(".sqlite").unwrap_or(name);
    match stem.rsplit_once(".v") {
        Some((hash, v)) => match v.parse() {
            Ok(v) => (hash, v),
            Err(_) => (stem, 1),
        },
        None => (stem, 1),
    }
}

fn file(path: &Path, p: &mut Private) -> Node {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (hash, schema) = parse_name(&name);
    p.note_index_hash(hash);
    let current = Index::is_current_file(path);
    let meta = std::fs::metadata(path);
    let mut n = Node::map()
        .with("name", name.as_str())
        .with("size", meta.as_ref().ok().map(|m| m.len()))
        .with("schema", schema)
        .with("current", current);
    if !current {
        return n;
    }
    let report = match inspect_file(path, INDEX_BUSY) {
        Ok(r) => r,
        Err(e) => return n.with("error", e.to_string()),
    };
    if let Some(root) = &report.root {
        p.note_root(&root.to_string_lossy());
    }
    let mut last_gc_at = None;
    let mut meta = Vec::new();
    for (key, v) in report.meta {
        let v = match v {
            MetaValue::Int(i) => Node::Int(i),
            MetaValue::Text(t) => Node::Str(t),
            MetaValue::Bytes(len) => Node::Str(format!("{len} bytes")),
        };
        if key == "last_gc_at" {
            last_gc_at = Some(v);
        } else {
            meta.push((key, v));
        }
    }
    let rows = report
        .rows
        .into_iter()
        .map(|(table, count)| (table, Node::from(count)))
        .collect();
    n = n
        .with("root", report.root.as_deref().map(Node::path))
        .with("root_exists", report.root.as_deref().map(Path::exists));
    if let Some(at) = last_gc_at {
        n = n.with("last_gc_at", at);
    }
    n.with("meta", Node::Map(meta))
        .with("rows", Node::Map(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_give_hash_and_schema() {
        assert_eq!(parse_name("ab12.v2.sqlite"), ("ab12", 2));
        assert_eq!(parse_name("ab12.sqlite"), ("ab12", 1));
        assert_eq!(parse_name("ab12.vx.sqlite"), ("ab12.vx", 1));
    }

    /// A real index: its root and rows are read, its hash recorded, and a
    /// file of another schema is listed by name and size only.
    #[test]
    fn reads_an_index_without_writing() {
        let state = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        drop(Index::open(state.path(), root.path()).unwrap());
        let dir = state.path().join("index");
        std::fs::write(dir.join("ffff.sqlite"), b"old").unwrap();
        let mut p = Private::default();
        let g = group(&dir, &mut p);
        let Some(Node::List(files)) = g.get("files") else {
            panic!("{g:?}");
        };
        assert_eq!(files.len(), 2, "{files:?}");
        let current = files
            .iter()
            .find(|f| f.get("current") == Some(&Node::Bool(true)))
            .expect("the current file");
        assert_eq!(current.get("error"), None, "{current:?}");
        assert_eq!(current.get("root_exists"), Some(&Node::Bool(true)));
        assert!(matches!(current.get("rows"), Some(Node::Map(r)) if !r.is_empty()));
        let old = files
            .iter()
            .find(|f| f.get("name") == Some(&Node::Str("ffff.sqlite".into())))
            .expect("the old file");
        assert_eq!(old.get("schema"), Some(&Node::Int(1)));
        assert_eq!(old.get("rows"), None);
        assert!(p.index_hashes.contains(&"ffff".to_string()), "{p:?}");
        assert_eq!(p.roots.len(), 1, "{p:?}");
    }
}
