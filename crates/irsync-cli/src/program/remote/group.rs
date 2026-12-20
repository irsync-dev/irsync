//! The changes queued by `begin` in the admin prompt, until `commit`.
//!
//! Pure bookkeeping: no I/O. The group holds what the server would hold
//! (at most [`ADMIN_MAX_CHANGES`] changes and [`ADMIN_MAX_PENDING`] encoded
//! bytes), so a change the server would drop the transaction for is
//! refused before it is queued.

// Used by the shell, which the next change adds.
#![allow(dead_code)]

use anyhow::bail;
use irsync_client::admin::Nacked;
use irsync_daemon::daemon::{ADMIN_MAX_CHANGES, ADMIN_MAX_PENDING};
use irsync_engine::fs::paths::escape_text;
use irsync_proto::v1::{change::Op, Change};
use prost::Message;

/// A queued change with the line it is shown as.
pub struct Queued {
    pub change: Change,
    pub shown: String,
}

/// The changes of an open group, in the order they were queued.
#[derive(Default)]
pub struct Group {
    items: Vec<Queued>,
    /// Encoded size of every change in `items`, as the server counts it.
    bytes: usize,
    failed: bool,
}

impl Group {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues `change`, shown as `shown`; returns how many are queued now.
    /// Refuses a change that would pass what the server takes. `server` is
    /// the name as typed, for the message.
    pub fn push(&mut self, server: &str, change: Change, shown: String) -> anyhow::Result<usize> {
        let size = change.encoded_len();
        let server = escape_text(server);
        if self.items.len() >= ADMIN_MAX_CHANGES {
            bail!("the group is full: {server} takes at most {ADMIN_MAX_CHANGES} changes");
        }
        if self.bytes + size > ADMIN_MAX_PENDING {
            bail!(
                "the group is full: {server} takes at most {} MiB of changes",
                ADMIN_MAX_PENDING / (1024 * 1024)
            );
        }
        self.bytes += size;
        self.items.push(Queued { change, shown });
        Ok(self.items.len())
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn items(&self) -> &[Queued] {
        &self.items
    }

    /// The changes to send, in order.
    pub fn changes(&self) -> Vec<Change> {
        self.items.iter().map(|q| q.change.clone()).collect()
    }

    /// A line of piped input failed inside the group: it must not commit.
    pub fn mark_failed(&mut self) {
        self.failed = true;
    }

    pub fn failed(&self) -> bool {
        self.failed
    }
}

/// `1 change` or `N changes`.
pub fn changes_text(n: usize) -> String {
    if n == 1 {
        "1 change".to_string()
    } else {
        format!("{n} changes")
    }
}

/// The reason of a rejected commit: `change N (line): reason`, or just the
/// reason when the server blames the whole group (or names no change of it).
pub fn nack_text(n: &Nacked, group: &Group) -> String {
    let queued = usize::try_from(n.change)
        .ok()
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| group.items.get(i).map(|q| (i + 1, q)));
    match queued {
        Some((i, q)) => format!(
            "irsync remote: change {i} ({}): {}",
            escape_text(&q.shown),
            escape_text(&n.reason)
        ),
        None => format!("irsync remote: {}", escape_text(&n.reason)),
    }
}

/// `word` as one word of a typed line: unchanged when it has only
/// characters no shell treats specially, else in single quotes.
fn word(w: &str) -> String {
    let plain = !w.is_empty()
        && !w.starts_with('~')
        && w.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-+=:,./@%~".contains(c));
    if plain {
        return w.to_string();
    }
    let inner = if esh::Quoting::native() == esh::Quoting::PowerShell {
        w.replace('\'', "''")
    } else {
        w.replace('\'', r"'\''")
    };
    format!("'{inner}'")
}

/// The command that stands for `change`, spelled as `irsync remote SERVER`
/// takes it, for a change queued without a typed line.
pub fn rebuilt(change: &Change) -> String {
    let mut words: Vec<String> = Vec::new();
    let flag = |on: bool, name: &str, words: &mut Vec<String>| {
        if on {
            words.push(name.to_string());
        }
    };
    match &change.op {
        None => return String::new(),
        Some(Op::ExportAdd(a)) => {
            words.extend(["export", "add"].map(String::from));
            words.push(word(&a.target));
            flag(a.read_only, "--read-only", &mut words);
            flag(a.index_at_start, "--index-at-start", &mut words);
        }
        Some(Op::ExportRemove(r)) => {
            words.extend(["export", "remove"].map(String::from));
            words.push(word(&r.name));
        }
        Some(Op::ExportSet(s)) => {
            words.extend(["export", "set"].map(String::from));
            words.push(word(&s.name));
            words.extend(s.settings.iter().map(|v| word(v)));
        }
        Some(Op::ExportRename(r)) => {
            words.extend(["export", "rename"].map(String::from));
            words.extend([word(&r.old), word(&r.new)]);
        }
        Some(Op::GrantAdd(g)) => {
            words.extend(["grant", "add"].map(String::from));
            words.extend([word(&g.export), word(&g.who)]);
            flag(g.ro, "--ro", &mut words);
        }
        Some(Op::GrantRemove(g)) => {
            words.extend(["grant", "remove"].map(String::from));
            words.extend([word(&g.export), word(&g.who)]);
        }
        Some(Op::ClientAdd(c)) => {
            words.extend(["client", "add"].map(String::from));
            words.push(word(&c.name));
            let id = <[u8; 32]>::try_from(c.id.as_slice())
                .ok()
                .and_then(|b| iroh::EndpointId::from_bytes(&b).ok());
            words.push(id.map_or_else(|| "?".to_string(), |id| id.to_string()));
        }
        Some(Op::ClientRemove(c)) => {
            words.extend(["client", "remove"].map(String::from));
            words.push(word(&c.name));
            flag(c.force, "--force", &mut words);
        }
        Some(Op::ClientRename(c)) => {
            words.extend(["client", "rename"].map(String::from));
            words.extend([word(&c.old), word(&c.new)]);
        }
        Some(Op::ClientSet(c)) => {
            words.extend(["client", "set"].map(String::from));
            words.push(word(&c.name));
            words.extend(c.settings.iter().map(|v| word(v)));
        }
    }
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use irsync_proto::v1::{ExportAdd, ExportSet, GrantRemove};

    fn add(name: &str) -> Change {
        Change {
            op: Some(Op::ExportAdd(ExportAdd {
                target: format!("{name}:~/{name}"),
                ..ExportAdd::default()
            })),
        }
    }

    fn set_of(len: usize) -> Change {
        Change {
            op: Some(Op::ExportSet(ExportSet {
                name: "photos".into(),
                settings: vec![format!("k={}", "x".repeat(len))],
            })),
        }
    }

    #[test]
    fn a_group_refuses_the_101st_change() {
        let mut g = Group::new();
        for i in 0..100 {
            assert_eq!(g.push("s", add("a"), "x".into()).unwrap(), i + 1);
        }
        let e = g.push("s", add("a"), "x".into()).unwrap_err();
        assert_eq!(
            e.to_string(),
            "the group is full: s takes at most 100 changes"
        );
        assert_eq!(g.len(), 100);
    }

    #[test]
    fn a_group_refuses_past_one_mib() {
        let mut g = Group::new();
        let mut err = None;
        for _ in 0..30 {
            match g.push("s", set_of(60 * 1024), "x".into()) {
                Ok(_) => {}
                Err(e) => {
                    err = Some(e.to_string());
                    break;
                }
            }
            let bytes: usize = g.items().iter().map(|q| q.change.encoded_len()).sum();
            assert!(bytes <= ADMIN_MAX_PENDING);
        }
        assert_eq!(
            err.unwrap(),
            "the group is full: s takes at most 1 MiB of changes"
        );
        assert_eq!(g.len(), 17);
    }

    #[test]
    fn a_full_group_names_the_server_escaped() {
        let mut g = Group::new();
        for _ in 0..100 {
            g.push("a\nb", add("a"), "x".into()).unwrap();
        }
        let e = g.push("a\nb", add("a"), "x".into()).unwrap_err();
        assert!(!e.to_string().contains('\n'), "{e}");
    }

    #[test]
    fn changes_and_failure_are_kept() {
        let mut g = Group::new();
        assert!(g.is_empty() && !g.failed());
        g.push("s", add("a"), "export add a:~/a".into()).unwrap();
        g.mark_failed();
        assert!(g.failed());
        assert_eq!(g.changes(), vec![add("a")]);
        assert_eq!(g.items()[0].shown, "export add a:~/a");
    }

    #[test]
    fn changes_text_counts() {
        assert_eq!(changes_text(0), "0 changes");
        assert_eq!(changes_text(1), "1 change");
        assert_eq!(changes_text(2), "2 changes");
    }

    fn op(op: Op) -> String {
        rebuilt(&Change { op: Some(op) })
    }

    #[test]
    fn rebuilt_reads_like_the_command() {
        assert_eq!(
            op(Op::ExportAdd(ExportAdd {
                target: "photos:~/Photos".into(),
                read_only: true,
                index_at_start: false,
            })),
            "export add photos:~/Photos --read-only"
        );
        assert_eq!(
            op(Op::ExportAdd(ExportAdd {
                target: "p:/a".into(),
                read_only: true,
                index_at_start: true,
            })),
            "export add p:/a --read-only --index-at-start"
        );
        assert_eq!(
            op(Op::GrantRemove(GrantRemove {
                export: "photos".into(),
                who: "bob".into()
            })),
            "grant remove photos bob"
        );
        assert_eq!(
            op(Op::GrantAdd(irsync_proto::v1::GrantAdd {
                export: "photos".into(),
                who: "bob".into(),
                ro: true
            })),
            "grant add photos bob --ro"
        );
        assert_eq!(
            op(Op::ClientRemove(irsync_proto::v1::ClientRemove {
                name: "bob".into(),
                force: true
            })),
            "client remove bob --force"
        );
        assert_eq!(
            op(Op::ClientRename(irsync_proto::v1::ClientRename {
                old: "a".into(),
                new: "b".into()
            })),
            "client rename a b"
        );
        assert_eq!(
            op(Op::ExportRename(irsync_proto::v1::ExportRename {
                old: "a".into(),
                new: "b".into()
            })),
            "export rename a b"
        );
        assert_eq!(
            op(Op::ExportRemove(irsync_proto::v1::ExportRemove {
                name: "a".into()
            })),
            "export remove a"
        );
        assert_eq!(
            op(Op::ExportSet(ExportSet {
                name: "photos".into(),
                settings: vec!["k=v".into(), "read_only=true".into()]
            })),
            "export set photos k=v read_only=true"
        );
        assert_eq!(
            op(Op::ClientSet(irsync_proto::v1::ClientSet {
                name: "bob".into(),
                settings: vec!["admin=rw".into()]
            })),
            "client set bob admin=rw"
        );
        let id = iroh::SecretKey::from_bytes(&[7u8; 32]).public();
        let text = id.to_string();
        assert_eq!(
            op(Op::ClientAdd(irsync_proto::v1::ClientAdd {
                name: "bob".into(),
                id: id.as_bytes().to_vec()
            })),
            format!("client add bob {text}")
        );
    }

    #[cfg(unix)]
    #[test]
    fn rebuilt_quotes_what_a_shell_would_split() {
        let line = op(Op::GrantAdd(irsync_proto::v1::GrantAdd {
            export: "my photos".into(),
            who: "it's #1".into(),
            ro: false,
        }));
        assert_eq!(line, r"grant add 'my photos' 'it'\''s #1'");
        let words = esh::Quoting::Posix.split(&line).unwrap();
        assert_eq!(words, ["grant", "add", "my photos", "it's #1"]);
        let empty = op(Op::ExportRemove(irsync_proto::v1::ExportRemove {
            name: String::new(),
        }));
        assert_eq!(empty, "export remove ''");
    }

    #[test]
    fn nack_text_names_the_typed_line() {
        let mut g = Group::new();
        for (n, shown) in ["export add a:~/A", "export add b:~/B", "export add a:~/A"]
            .iter()
            .enumerate()
        {
            g.push("s", add(&n.to_string()), (*shown).into()).unwrap();
        }
        let nack = |change| Nacked {
            change,
            reason: "exists".into(),
        };
        assert_eq!(
            nack_text(&nack(3), &g),
            "irsync remote: change 3 (export add a:~/A): exists"
        );
        assert_eq!(nack_text(&nack(0), &g), "irsync remote: exists");
        assert_eq!(nack_text(&nack(4), &g), "irsync remote: exists");
    }
}
