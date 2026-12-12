//! The config file as TOML reads it, before irsync checks it: every key in
//! file order, and the private values it names.

use toml_edit::{DocumentMut, Item, Value};

use super::{NameKind, Private};
use crate::program::show::node::Node;

/// Every key the document sets, as `{key, value}` maps, in the order the
/// file has them. A key is spelled as `config list` spells it (dotted, each
/// part quoted where TOML needs it).
pub(super) fn keys(doc: &DocumentMut) -> Vec<Node> {
    let mut out = Vec::new();
    // Keys before the first table header come first.
    walk_table(doc.as_table(), &mut Vec::new(), -1, &mut out);
    // Stable: keys of one table keep their order.
    out.sort_by_key(|(pos, _, _)| *pos);
    out.into_iter()
        .map(|(_, key, value)| Node::map().with("key", key).with("value", value))
        .collect()
}

/// A key found while walking: the position of the table it is in, its
/// dotted name and its value.
type Found = (isize, String, Node);

fn walk_table(t: &toml_edit::Table, key: &mut Vec<String>, pos: isize, out: &mut Vec<Found>) {
    for (k, item) in t.iter() {
        key.push(k.to_string());
        walk_item(item, key, pos, out);
        key.pop();
    }
}

fn walk_item(item: &Item, key: &mut Vec<String>, pos: isize, out: &mut Vec<Found>) {
    match item {
        Item::None => {}
        // A table with a header of its own sits where the header is; a
        // dotted or implied one, where its parent is.
        Item::Table(t) => walk_table(t, key, t.position().unwrap_or(pos), out),
        Item::ArrayOfTables(a) => {
            for (i, t) in a.iter().enumerate() {
                key.push(i.to_string());
                walk_table(t, key, t.position().unwrap_or(pos), out);
                key.pop();
            }
        }
        Item::Value(Value::InlineTable(t)) => {
            for (k, v) in t.iter() {
                key.push(k.to_string());
                walk_item(&Item::Value(v.clone()), key, pos, out);
                key.pop();
            }
        }
        Item::Value(v) => out.push((pos, dotted(key), value(v))),
    }
}

fn dotted(key: &[String]) -> String {
    let parts: Vec<String> = key
        .iter()
        .map(|k| irsync_engine::config::writer::key(k))
        .collect();
    parts.join(".")
}

/// A value as the file holds it: booleans, integers and strings as
/// themselves, an array item by item, anything else as TOML writes it.
fn value(v: &Value) -> Node {
    match v {
        Value::String(s) => Node::Str(s.value().clone()),
        Value::Integer(i) => Node::Int(*i.value()),
        Value::Boolean(b) => Node::Bool(*b.value()),
        Value::Array(a) => Node::List(a.iter().map(value).collect()),
        other => Node::Str(other.to_string().trim().to_string()),
    }
}

/// The strings at `item`: one string, or each string of an array.
fn strings(item: Option<&Item>) -> Vec<String> {
    match item {
        Some(Item::Value(Value::String(s))) => vec![s.value().clone()],
        Some(Item::Value(Value::Array(a))) => a
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// Records what `doc` names that is private: the server, client and export
/// names in file order, their ids, the export roots, and every address,
/// ssh destination, relay URL and telemetry endpoint.
pub(super) fn note(doc: &DocumentMut, p: &mut Private) {
    for (kind, table) in [
        (NameKind::Server, "servers"),
        (NameKind::Client, "clients"),
        (NameKind::Export, "exports"),
    ] {
        let Some(entries) = doc.get(table).and_then(Item::as_table_like) else {
            continue;
        };
        for (name, item) in entries.iter() {
            p.note_name(kind, name);
            let Some(e) = item.as_table_like() else {
                continue;
            };
            match kind {
                NameKind::Server => {
                    strings(e.get("endpoint_id"))
                        .iter()
                        .for_each(|s| p.note_id(s));
                    strings(e.get("address"))
                        .iter()
                        .for_each(|s| p.note_secret(s));
                    note_relay(e.get("relay"), p);
                    // `user@host`, and the other names it is reached by.
                    for key in ["ssh", "ssh_aliases"] {
                        strings(e.get(key)).iter().for_each(|s| p.note_secret(s));
                    }
                }
                NameKind::Client => strings(e.get("client_id"))
                    .iter()
                    .for_each(|s| p.note_id(s)),
                NameKind::Export => strings(e.get("path")).iter().for_each(|s| p.note_root(s)),
            }
        }
    }
    for table in ["defaults", "daemon"] {
        note_relay(doc.get(table).and_then(|t| t.get("relay")), p);
    }
    let daemon = doc.get("daemon");
    for key in ["listen", "debug_addr"] {
        strings(daemon.and_then(|d| d.get(key)))
            .iter()
            .for_each(|s| p.note_secret(s));
    }
    strings(doc.get("telemetry").and_then(|t| t.get("otlp_endpoint")))
        .iter()
        .for_each(|s| p.note_secret(s));
}

/// A relay that is a URL; `connect`, `transfer` and `disabled` are words.
fn note_relay(item: Option<&Item>, p: &mut Private) {
    for r in strings(item) {
        if r.contains("://") {
            p.note_secret(&r);
        }
    }
}

/// Whether the document sets the key at `path`.
pub(super) fn has(doc: &DocumentMut, path: &[&str]) -> bool {
    let mut item = doc.as_item();
    for part in path {
        match item.get(part) {
            Some(i) if !i.is_none() => item = i,
            _ => return false,
        }
    }
    true
}
