//! Hides what is private in the facts `show` prints (ADR-0042, "What
//! `--redacted` hides").
//!
//! Every value [`Private`] recorded gets one stand-in, the same in every
//! group: the home is `~`, roots `<root-1>`, names `server-1`, ids their
//! first 8 characters, the rest `<set>`, `<user>`, `<host>` or `<uid>`.
//! Free text is searched for every value at once, longest first, so a
//! short value never cuts into a longer one and leaves part of it showing.
//! A stand-in once put in is never searched again: a server called `set`
//! does not turn `<set>` into `<server-1>`.

use irsync_engine::config::{keys, reader, writer};

use super::facts::{
    is_private_var, NameKind, Private, OPEN_TO_OTHERS, OTHER_ERROR, PASSPHRASE, TOML_SYNTAX,
    UNKNOWN_KEY,
};

/// The kinds of a config error, which a hidden error keeps.
const ERROR_KINDS: [&str; 4] = [TOML_SYNTAX, UNKNOWN_KEY, OPEN_TO_OTHERS, OTHER_ERROR];
use super::node::Node;

/// The config keys whose string values are one of a fixed set of words,
/// so a redacted dump keeps them. Read from the shapes in
/// `irsync-engine/src/config/reader.rs`: the rights of a client, and the
/// enum keys.
const KEPT_KEYS: &[&str] = &[
    "admin",
    "all_exports",
    "all_paths",
    "congestion",
    "pq_key_exchange",
    "ciphers",
    "otlp_protocol",
];

/// A value shorter than this is matched only as a whole word, so a short
/// address or variable value (`1`, `/`) does not eat every match.
const SHORT: usize = 4;

/// Where a recorded value may match in free text.
#[derive(Debug, Clone, Copy)]
enum Bound {
    /// Anywhere.
    Any,
    /// Only with no word character on either side.
    Word,
    /// Only with no ASCII letter or digit on either side: `-`, `_` and
    /// `.` are bounds too. For the user, host and uid, which paths and
    /// names join with those (`/home-alice-x`, `claude-1000`).
    Alnum,
    /// A number: as a word, and not where a `.` joins it to another
    /// digit, so uid 0 does not eat the zeros of a version or an address,
    /// but `1000.service` and `uid 1000.` still hide it.
    Number,
    /// A number bounded as [`Bound::Alnum`], with the `.` rule of
    /// [`Bound::Number`]: the uid.
    AlnumNumber,
    /// A whole path, for roots and the home: no word or path character
    /// before (or right after Windows' `\\?\` or `\\?\UNC\`, or a
    /// `file://` URL's scheme, as in `file:///srv/data`); after, the
    /// end, a separator or another character that is not a word
    /// character. A `.` after ends it only when no word character follows
    /// the `.`: `/tmp.X` and `/data.bak` are other folders, but a path at
    /// the end of a sentence (`/srv/acme.`) is the path.
    Path,
}

impl Bound {
    /// Whether a match of `s[start..end]` is bounded so.
    fn allows(self, s: &str, start: usize, end: usize) -> bool {
        let (left, right) = (&s[..start], &s[end..]);
        let before = left.chars().next_back();
        let after = right.chars().next();
        match self {
            Bound::Any => true,
            Bound::Word => !is_word(before) && !is_word(after),
            Bound::Alnum => !is_alnum(before) && !is_alnum(after),
            Bound::Number | Bound::AlnumNumber => {
                let dot_digit_before = left
                    .strip_suffix('.')
                    .is_some_and(|l| l.ends_with(|c: char| c.is_ascii_digit()));
                let dot_digit_after = right
                    .strip_prefix('.')
                    .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
                let word = if matches!(self, Bound::Number) {
                    Bound::Word
                } else {
                    Bound::Alnum
                };
                word.allows(s, start, end) && !dot_digit_before && !dot_digit_after
            }
            Bound::Path => {
                let starts = (!is_word(before) && !matches!(before, Some('/' | '\\' | '.')))
                    || left.ends_with(r"\\?\")
                    || left.ends_with(r"\\?\UNC\")
                    || ends_with_ignore_case(left, "file://");
                let ends = match after {
                    Some('.') => !is_word(right[1..].chars().next()),
                    c => !is_word(c),
                };
                starts && ends
            }
        }
    }
}

/// `v` without the path separators it ends with, unless that leaves
/// nothing or a drive (`/`, `C:\`): those stay whole.
fn trim_separators(v: &str) -> &str {
    let t = v.trim_end_matches(['/', '\\']);
    if t.is_empty() || t.ends_with(':') {
        v
    } else {
        t
    }
}

/// Text of letters, digits, `_`, `-` and `.` only: a plain word, such as a
/// service name or a protocol, rather than a token, address or URL.
pub(super) fn plain_word(v: &str) -> bool {
    v.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// A word character: a letter, digit, `_` or `-`. Letters and digits of
/// any script count, so `/srv/dataé` is another folder than `/srv/data`.
fn is_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

/// A letter or digit, of any script.
fn is_alnum(c: Option<char>) -> bool {
    c.is_some_and(char::is_alphanumeric)
}

/// Whether `s` ends with `suffix`, ignoring ASCII case.
fn ends_with_ignore_case(s: &str, suffix: &str) -> bool {
    s.len() >= suffix.len()
        && s.as_bytes()[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
}

/// One recorded value and what it becomes.
#[derive(Debug)]
struct Rule {
    value: String,
    standin: String,
    bound: Bound,
}

/// Hides the values one [`Private`] recorded, in free text and in a tree of
/// facts.
#[derive(Debug)]
pub struct Redactor {
    /// Longest value first.
    rules: Vec<Rule>,
    /// Each name, its kind and its stand-in, in config order.
    names: Vec<(NameKind, String, String)>,
    /// Roots and ids with their stand-ins: a config value that is one of
    /// them exactly shows the stand-in.
    whole: Vec<(String, String)>,
    /// Each index file's hash and its stand-in `index-N`.
    index_hashes: Vec<(String, String)>,
}

impl Redactor {
    pub fn new(p: &Private) -> Redactor {
        let mut names = Vec::new();
        let (mut servers, mut clients, mut exports) = (0, 0, 0);
        for (kind, name) in &p.names {
            let (count, word) = match kind {
                NameKind::Server => (&mut servers, "server"),
                NameKind::Client => (&mut clients, "client"),
                NameKind::Export => (&mut exports, "export"),
            };
            *count += 1;
            names.push((*kind, name.clone(), format!("{word}-{count}")));
        }
        let ids: Vec<(String, String)> = p
            .ids
            .iter()
            .map(|id| {
                (
                    id.clone(),
                    format!("{}…", id.chars().take(8).collect::<String>()),
                )
            })
            .collect();
        let roots: Vec<(String, String)> = (p.roots.iter().enumerate())
            .map(|(i, r)| (r.clone(), format!("<root-{}>", i + 1)))
            .collect();

        // In the order the ADR gives them: when one value was recorded
        // twice, the first rule for it wins.
        let mut rules = Vec::new();
        let mut add = |value: &str, standin: &str, bound: Bound| {
            let taken = rules
                .iter()
                .any(|r: &Rule| r.value.eq_ignore_ascii_case(value));
            if value.is_empty() || taken {
                return;
            }
            let bound = match bound {
                Bound::Any | Bound::Word if value.bytes().all(|b| b.is_ascii_digit()) => {
                    Bound::Number
                }
                Bound::Alnum if value.bytes().all(|b| b.is_ascii_digit()) => Bound::AlnumNumber,
                Bound::Any if value.chars().count() < SHORT => Bound::Word,
                b => b,
            };
            rules.push(Rule {
                value: value.to_string(),
                standin: standin.to_string(),
                bound,
            });
        };
        for (id, standin) in &ids {
            add(id, standin, Bound::Any);
        }
        for line in &p.public_keys {
            add(line, "<hidden>", Bound::Any);
        }
        for secret in &p.secrets {
            let bound = if plain_word(secret) {
                Bound::Word
            } else {
                Bound::Any
            };
            add(secret, "<set>", bound);
        }
        let index_hashes: Vec<(String, String)> = (p.index_hashes.iter().enumerate())
            .map(|(i, h)| (h.clone(), format!("index-{}", i + 1)))
            .collect();
        for (hash, standin) in &index_hashes {
            add(hash, standin, Bound::Any);
        }
        for (root, standin) in &roots {
            add(trim_separators(root), standin, Bound::Path);
        }
        if let Some(home) = &p.home {
            add(trim_separators(home), "~", Bound::Path);
        }
        for (_, name, standin) in &names {
            add(name, standin, Bound::Word);
        }
        for (value, standin) in [(&p.user, "<user>"), (&p.host, "<host>"), (&p.uid, "<uid>")] {
            if let Some(v) = value {
                add(v, standin, Bound::Alnum);
            }
        }
        // Stable: equal lengths keep the order above.
        rules.sort_by_key(|r| std::cmp::Reverse(r.value.len()));

        let mut whole = roots;
        whole.extend(ids);
        Redactor {
            rules,
            names,
            whole,
            index_hashes,
        }
    }

    /// `s` with every recorded value replaced by its stand-in.
    pub fn text(&self, s: &str) -> String {
        let mut parts = vec![Part {
            was: s.to_string(),
            now: None,
        }];
        for rule in &self.rules {
            parts = replace(s, &parts, rule);
        }
        parts
            .iter()
            .map(|p| p.now.as_deref().unwrap_or(&p.was))
            .collect()
    }

    /// `n` with what is private hidden, field by field (see the module
    /// documentation and ADR-0042).
    pub fn node(&self, n: &Node) -> Node {
        match n {
            Node::Str(s) => Node::Str(self.text(s)),
            Node::List(items) => Node::List(items.iter().map(|i| self.node(i)).collect()),
            Node::Map(entries) => self.map(n, entries),
            Node::Null | Node::Bool(_) | Node::Int(_) => n.clone(),
        }
    }

    fn map(&self, n: &Node, entries: &[(String, Node)]) -> Node {
        // The config group: the only map with both of these.
        let config = n.get("parses").is_some() && n.get("keys").is_some();
        // The index group.
        let index = n.get("dir").is_some() && n.get("files").is_some();
        // A variable of irsync's or OpenTelemetry's, the passphrase's too:
        // its value shows only as set.
        let private_var = matches!(
            n.get("name"),
            Some(Node::Str(name)) if name == PASSPHRASE || is_private_var(name)
        );
        let error_kind = match n.get("error_kind") {
            Some(Node::Str(k)) if config && ERROR_KINDS.contains(&k.as_str()) => Some(k.as_str()),
            _ => None,
        };
        let entries = entries
            .iter()
            .map(|(k, v)| {
                let v = match (k.as_str(), v) {
                    ("public_key", Node::Null) => Node::Null,
                    ("public_key", _) => Node::from("<hidden>"),
                    ("keys", Node::List(keys)) if config => {
                        Node::List(keys.iter().map(|e| self.config_entry(e)).collect())
                    }
                    ("error", Node::Str(e)) if config => Node::Str(config_error(e, error_kind)),
                    // irsync's own words: kept as they are.
                    ("error_kind", _) if error_kind.is_some() => v.clone(),
                    ("files", Node::List(files)) if index => Node::List(
                        (files.iter().enumerate())
                            .map(|(i, f)| self.index_file(i, f))
                            .collect(),
                    ),
                    ("value", Node::Null) if private_var => Node::Null,
                    ("value", _) if private_var => Node::from("<set>"),
                    _ => self.node(v),
                };
                (self.field(k), v)
            })
            .collect();
        Node::Map(entries)
    }

    /// A map key. The code names its fields in lower case (`path`,
    /// `root`), and those stay, even when a server has the same name;
    /// any other key is free text.
    fn field(&self, k: &str) -> String {
        let plain = !k.is_empty()
            && k.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if plain {
            k.to_string()
        } else {
            self.text(k)
        }
    }

    /// One `{key, value}` of the config dump: the name in the key becomes
    /// its stand-in, and the value is kept only when it cannot be private.
    /// The parts of the key that are irsync's own key names stay as they
    /// are, so a value recorded elsewhere (`IRSYNC_RSH=ssh`) cannot rename
    /// a key (`servers.nas.ssh`). A part irsync does not know is free text.
    fn config_entry(&self, e: &Node) -> Node {
        let (Some(Node::Str(key)), Some(value)) = (e.get("key"), e.get("value")) else {
            return self.node(e);
        };
        let Some(parts) = reader::dotted_key(key) else {
            return Node::map()
                .with("key", self.text(key))
                .with("value", self.config_value(None, value));
        };
        let kind = match parts.first().map(String::as_str) {
            Some("servers") => Some(NameKind::Server),
            Some("clients") => Some(NameKind::Client),
            Some("exports") => Some(NameKind::Export),
            _ => None,
        };
        let shown: Vec<String> = (parts.iter().enumerate())
            .map(|(i, part)| {
                // The part of the key pattern this part is: a key name, `*`
                // for a name, or nothing for a key irsync does not know.
                let pattern = keys::find(&parts[..=i]).and_then(|k| k.path.split('.').nth(i));
                match pattern {
                    Some("*") => {
                        let named =
                            (self.names.iter()).find(|(k, n, _)| Some(*k) == kind && n == part);
                        match named {
                            Some((_, _, standin)) => standin.clone(),
                            None => writer::key(&self.text(part)),
                        }
                    }
                    Some(_) => writer::key(part),
                    None => writer::key(&self.text(part)),
                }
            })
            .collect();
        Node::map()
            .with("key", shown.join("."))
            .with("value", self.config_value(parts.last(), value))
    }

    /// A config value: booleans and numbers as they are; the value of a
    /// key in [`KEPT_KEYS`] when it is one word; a value that is exactly a
    /// name, root or id as its stand-in; any other string `<set>`.
    fn config_value(&self, key: Option<&String>, v: &Node) -> Node {
        match v {
            Node::Null | Node::Bool(_) | Node::Int(_) => v.clone(),
            Node::List(items) => {
                Node::List(items.iter().map(|i| self.config_value(key, i)).collect())
            }
            Node::Str(s) => {
                let kept = key.is_some_and(|k| KEPT_KEYS.contains(&k.as_str()))
                    && !s.is_empty()
                    && s.chars().all(|c| is_word(Some(c)));
                if kept {
                    return Node::Str(self.text(s));
                }
                let standin = (self.names.iter().map(|(_, n, st)| (n, st)))
                    .chain(self.whole.iter().map(|(v, st)| (v, st)))
                    .find(|(value, _)| *value == s)
                    .map(|(_, st)| st.clone());
                Node::Str(standin.unwrap_or_else(|| "<set>".to_string()))
            }
            Node::Map(_) => Node::from("<set>"),
        }
    }

    /// One file of the index group: its name, a hash of its root's path,
    /// becomes `index-N.vS.sqlite`, with the `N` its hash has in free text
    /// too (the files of one root share it). A hash not recorded takes
    /// the file's place in the list.
    fn index_file(&self, i: usize, f: &Node) -> Node {
        let Node::Map(entries) = self.node(f) else {
            return self.node(f);
        };
        let standin = match f.get("name") {
            Some(Node::Str(name)) => self
                .index_hashes
                .iter()
                .find(|(h, _)| {
                    name.strip_prefix(h.as_str())
                        .is_some_and(|r| r.starts_with('.'))
                })
                .map(|(_, st)| st.clone()),
            _ => None,
        }
        .unwrap_or_else(|| format!("index-{}", i + 1));
        let name = match f.get("schema") {
            Some(Node::Int(s)) => format!("{standin}.v{s}.sqlite"),
            _ => format!("{standin}.sqlite"),
        };
        Node::Map(
            entries
                .into_iter()
                .map(|(k, v)| match k.as_str() {
                    "name" => (k, Node::Str(name.clone())),
                    _ => (k, v),
                })
                .collect(),
        )
    }
}

/// A hidden config error: its kind, which the facts found, and its place
/// in the file, and nothing else, since a TOML error quotes the line it
/// stops at. `unknown key at line 3`, `TOML syntax at line 3, column 9`,
/// `open to other users`; `<hidden>` when neither is known.
fn config_error(e: &str, kind: Option<&str>) -> String {
    match (kind, position(e)) {
        (Some(kind), Some(at)) => format!("{kind} at {at}"),
        (Some(kind), None) => kind.to_string(),
        (None, Some(at)) => at,
        (None, None) => "<hidden>".to_string(),
    }
}

/// A config error's place in the file: `line N, column M` from toml's own
/// message, `line N` from irsync's `PATH:N: message`.
fn position(e: &str) -> Option<String> {
    if let Some(at) = e.find("line ") {
        let rest = &e[at + "line ".len()..];
        let line: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if let Some(col) = rest[line.len()..].strip_prefix(", column ") {
            let col: String = col.chars().take_while(char::is_ascii_digit).collect();
            if !line.is_empty() && !col.is_empty() {
                return Some(format!("line {line}, column {col}"));
            }
        }
    }
    for (at, _) in e.match_indices(':') {
        let rest = &e[at + 1..];
        let line: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if !line.is_empty() && rest[line.len()..].starts_with(':') {
            return Some(format!("line {line}"));
        }
    }
    None
}

/// A piece of free text: as it was, and its stand-in once one replaced it.
#[derive(Debug, Clone)]
struct Part {
    was: String,
    now: Option<String>,
}

/// `parts` of `orig` with `rule` applied to each piece not yet replaced.
/// Whether a match is bounded is judged on `orig`, the text as it was,
/// also across pieces.
fn replace(orig: &str, parts: &[Part], rule: &Rule) -> Vec<Part> {
    let mut out = Vec::with_capacity(parts.len());
    let mut at = 0;
    for part in parts {
        if part.now.is_none() {
            split(orig, at, at + part.was.len(), rule, &mut out);
        } else {
            out.push(part.clone());
        }
        at += part.was.len();
    }
    out
}

/// Splits `orig[from..to]` where `rule` matches, ignoring ASCII case. A
/// match of valid UTF-8 in valid UTF-8 starts and ends on a character
/// boundary, since a lead or ASCII byte never equals a continuation byte.
fn split(orig: &str, from: usize, to: usize, rule: &Rule, out: &mut Vec<Part>) {
    let s = &orig[from..to];
    let (hay, needle) = (s.as_bytes(), rule.value.as_bytes());
    let (mut start, mut i) = (0, 0);
    while i + needle.len() <= hay.len() {
        if hay[i..i + needle.len()].eq_ignore_ascii_case(needle) {
            let end = i + needle.len();
            if rule.bound.allows(orig, from + i, from + end) {
                if start < i {
                    out.push(Part {
                        was: s[start..i].to_string(),
                        now: None,
                    });
                }
                out.push(Part {
                    was: s[i..end].to_string(),
                    now: Some(rule.standin.clone()),
                });
                (start, i) = (end, end);
                continue;
            }
        }
        i += 1;
    }
    if start < s.len() {
        out.push(Part {
            was: s[start..].to_string(),
            now: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "c3a4ec5a0b0a1f2e3d4c5b6a79881726354a5b6c7d8e9f0a1b2c3d4e5f60718";

    fn private() -> Private {
        Private {
            home: Some("/home/alice".into()),
            host: Some("box".into()),
            user: Some("alice".into()),
            uid: Some("1000".into()),
            names: vec![
                (NameKind::Server, "nas".into()),
                (NameKind::Client, "laptop".into()),
                (NameKind::Server, "pi".into()),
                (NameKind::Export, "photos".into()),
            ],
            roots: vec!["/home/alice/pics".into(), "/srv/data".into()],
            ids: vec![ID.into()],
            secrets: vec!["1.2.3.4:5".into()],
            public_keys: vec!["ssh-ed25519 AAAAC3Nza irsync".into()],
            index_hashes: vec!["0123abcd0123abcd".into()],
        }
    }

    /// A root or the home matches as a whole path only: not inside a
    /// longer folder name, and not where `.` and a word make another
    /// folder; at the end of a sentence it does.
    #[test]
    fn roots_and_home_are_whole_paths() {
        let p = Private {
            home: Some("/home/alice".into()),
            roots: vec!["/tmp".into(), "/s/data".into(), "/srv/acme".into()],
            ..Private::default()
        };
        let r = Redactor::new(&p);
        let cases = [
            ("/tmp/tmp.X/irsync.toml", "<root-1>/tmp.X/irsync.toml"),
            ("/tmp.Y/irsync.toml", "/tmp.Y/irsync.toml"),
            ("/s/database/st", "/s/database/st"),
            ("/s/data.bak", "/s/data.bak"),
            ("/s/data/x", "<root-2>/x"),
            ("/s/data-2", "/s/data-2"),
            ("roots /s/data, /srv/acme.", "roots <root-2>, <root-3>."),
            ("in /srv/acme.\nnext", "in <root-3>.\nnext"),
            ("/srv/acme..", "<root-3>.."),
            ("/x/s/data", "/x/s/data"),
            ("/home/alice.", "~."),
            ("/home/alice.old/x", "/home/alice.old/x"),
            ("/home/alicex", "/home/alicex"),
            ("/home/alice/tmp", "~/tmp"),
        ];
        for (input, want) in cases {
            assert_eq!(r.text(input), want, "for {input:?}");
        }
    }

    /// A root right after `file://` is the path the URL names.
    #[test]
    fn root_in_file_url() {
        let p = Private {
            roots: vec!["/srv/data".into()],
            ..Private::default()
        };
        let r = Redactor::new(&p);
        let cases = [
            ("file:///srv/data", "file://<root-1>"),
            ("FILE:///srv/data/x", "FILE://<root-1>/x"),
            ("file:///x/srv/data", "file:///x/srv/data"),
            ("http:///srv/data", "http:///srv/data"),
        ];
        for (input, want) in cases {
            assert_eq!(r.text(input), want, "for {input:?}");
        }
    }

    /// A letter of any script next to a value joins it into another word
    /// or folder, as an ASCII letter does.
    #[test]
    fn non_ascii_letters_are_word_characters() {
        let p = Private {
            home: Some("/home/alice".into()),
            user: Some("bob".into()),
            names: vec![(NameKind::Server, "nas".into())],
            roots: vec!["/srv/data".into()],
            ..Private::default()
        };
        let r = Redactor::new(&p);
        let cases = [
            ("/srv/dataé/x", "/srv/dataé/x"),
            ("/srv/data.ü", "/srv/data.ü"),
            ("/srv/data/é", "<root-1>/é"),
            ("/home/aliceß", "/home/aliceß"),
            ("nasö nas", "nasö server-1"),
            ("ébob bob", "ébob <user>"),
            ("«/srv/data»", "«<root-1>»"),
        ];
        for (input, want) in cases {
            assert_eq!(r.text(input), want, "for {input:?}");
        }
    }

    /// Public key lines are hidden whole, in free text too.
    #[test]
    fn public_key_lines_are_hidden() {
        let r = Redactor::new(&private());
        assert_eq!(
            r.text("client: ssh-ed25519 AAAAC3Nza irsync\n"),
            "client: <hidden>\n"
        );
    }

    /// The parts of a config key that are irsync's own key names stay,
    /// even when a server, secret or variable value has the same spelling;
    /// only the name part is replaced.
    #[test]
    fn config_key_names_stay() {
        let p = Private {
            names: vec![
                (NameKind::Server, "nas".into()),
                (NameKind::Server, "address".into()),
                (NameKind::Export, "relay".into()),
            ],
            secrets: vec!["ssh".into(), "defaults".into(), "hunter2xyz".into()],
            ..Private::default()
        };
        let r = Redactor::new(&p);
        let out = r.node(&config(&[
            ("servers.nas.ssh", "bob@h".into()),
            ("servers.address.address", Node::List(vec![])),
            ("exports.relay.path", "/x".into()),
            ("defaults.relay", "connect".into()),
            ("defaults.hunter2xyz", 1i64.into()),
            ("servers.nas.hunter2xyz", 1i64.into()),
        ]));
        let want = [
            "servers.server-1.ssh",
            "servers.server-2.address",
            "exports.export-1.path",
            "defaults.relay",
            "defaults.\"<set>\"",
            "servers.server-1.\"<set>\"",
        ];
        for (i, key) in want.iter().enumerate() {
            assert_eq!(value_of(&out, i).0, *key, "entry {i}");
        }
    }

    /// Every `IRSYNC_*` and `OTEL_*` variable shows its value as `<set>`
    /// by field; the others go through the free-text rule.
    #[test]
    fn irsync_and_otel_values_are_set() {
        let r = Redactor::new(&private());
        let var = |name: &str, value: Node| Node::map().with("name", name).with("value", value);
        let n = Node::map().with(
            "vars",
            Node::List(vec![
                var("IRSYNC_RSH", "ssh".into()),
                var("OTEL_SERVICE_NAME", "irsync".into()),
                var("OTEL_EXPORTER_OTLP_ENDPOINT", Node::Null),
                var("XDG_STATE_HOME", "/home/alice/st".into()),
            ]),
        );
        let out = r.node(&n);
        let Some(Node::List(vars)) = out.get("vars") else {
            panic!("no vars")
        };
        let values: Vec<_> = vars.iter().map(|v| v.get("value").unwrap()).collect();
        assert_eq!(
            values,
            [
                &Node::from("<set>"),
                &Node::from("<set>"),
                &Node::Null,
                &Node::from("~/st")
            ]
        );
    }

    fn config(keys: &[(&str, Node)]) -> Node {
        let keys = keys
            .iter()
            .map(|(k, v)| Node::map().with("key", *k).with("value", v.clone()))
            .collect();
        Node::map()
            .with("path", "/home/alice/.config/irsync/config.toml")
            .with("parses", true)
            .with("keys", Node::List(keys))
    }

    fn value_of(n: &Node, i: usize) -> (&str, &Node) {
        let Some(Node::List(keys)) = n.get("keys") else {
            panic!("no keys in {n:?}")
        };
        match (keys[i].get("key"), keys[i].get("value")) {
            (Some(Node::Str(k)), Some(v)) => (k, v),
            other => panic!("bad entry {other:?}"),
        }
    }

    #[test]
    fn ids_are_cut() {
        let r = Redactor::new(&private());
        assert_eq!(r.text(&format!("id {ID}.")), "id c3a4ec5a….");
        let n = Node::map().with("endpoint_id", ID);
        assert_eq!(
            n.get("endpoint_id").map(|v| r.node(v)),
            Some("c3a4ec5a…".into())
        );
    }

    #[test]
    fn secrets_are_set() {
        let r = Redactor::new(&private());
        assert_eq!(
            r.text("dial 1.2.3.4:5 failed; /x/0123abcd0123abcd.v3.sqlite"),
            "dial <set> failed; /x/index-1.v3.sqlite"
        );
    }

    #[test]
    fn home_becomes_tilde() {
        let r = Redactor::new(&private());
        let cases = [
            ("/home/alice/.config", "~/.config"),
            ("/home/alice", "~"),
            ("HOME=/home/alice", "HOME=~"),
            // Not the home: a longer name, or a path that only ends so.
            ("/home/alicex/y", "/home/alicex/y"),
            ("/mnt/home/alice/y", "/mnt/home/<user>/y"),
        ];
        for (input, want) in cases {
            assert_eq!(r.text(input), want, "for {input:?}");
        }
    }

    #[test]
    fn short_names_only_as_whole_words() {
        let p = Private {
            user: Some("u".into()),
            names: vec![(NameKind::Server, "a".into())],
            ..Private::default()
        };
        let r = Redactor::new(&p);
        assert_eq!(
            r.text("a: /data/u/a/backup alpha"),
            "server-1: /data/<user>/server-1/backup alpha"
        );
        // A word char is a letter, digit, `_` or `-`.
        assert_eq!(r.text("a-b a_b ab a.b"), "a-b a_b ab server-1.b");
    }

    #[test]
    fn names_are_numbered_by_kind() {
        let r = Redactor::new(&private());
        assert_eq!(
            r.text("nas pi laptop photos"),
            "server-1 server-2 client-1 export-1"
        );
    }

    #[test]
    fn user_host_and_uid_are_whole_words() {
        let r = Redactor::new(&private());
        assert_eq!(
            r.text("alice@box gui/1000 /data/alice/x 10000 boxes"),
            "<user>@<host> gui/<uid> /data/<user>/x 10000 boxes"
        );
    }

    /// The user, host and uid are hidden inside words that `-`, `_` or
    /// `.` join, but not inside a longer word.
    #[test]
    fn user_host_and_uid_inside_joined_words() {
        let p = Private {
            user: Some("mike".into()),
            host: Some("box".into()),
            uid: Some("1000".into()),
            ..Private::default()
        };
        let r = Redactor::new(&p);
        assert_eq!(
            r.text("/tmp/claude-1000/-home-mike-work-irsync/x"),
            "/tmp/claude-<uid>/-home-<user>-work-irsync/x"
        );
        assert_eq!(r.text("box-lan.local"), "<host>-lan.local");
        assert_eq!(
            r.text("mike_x mikey boxes 10000"),
            "<user>_x mikey boxes 10000"
        );
        assert_eq!(r.text("0.5.0 v1.1000.2"), "0.5.0 v1.1000.2");
    }

    /// A uid or a number at the end of a sentence or before a suffix is
    /// still hidden; only a `.` between digits keeps it.
    #[test]
    fn uid_next_to_a_dot() {
        let r = Redactor::new(&private());
        assert_eq!(
            r.text("Failed to start user@1000.service"),
            "Failed to start user@<uid>.service"
        );
        assert_eq!(
            r.text("permission denied for uid 1000."),
            "permission denied for uid <uid>."
        );
        assert_eq!(r.text("v1.1000.2"), "v1.1000.2");
    }

    /// A root or home recorded with a trailing separator still matches the
    /// path without it.
    #[test]
    fn trailing_separators_are_trimmed() {
        let p = Private {
            home: Some("/home/alice/".into()),
            roots: vec!["/srv/data/".into(), "/".into(), r"C:\".into()],
            ..Private::default()
        };
        let r = Redactor::new(&p);
        assert_eq!(
            r.text("cannot open /srv/data: No such file"),
            "cannot open <root-1>: No such file"
        );
        assert_eq!(r.text("/home/alice/.config"), "~/.config");
        // A lone `/` or a drive root stays as it is, matched as a word.
        assert_eq!(r.text(r"x / y C:\"), "x <root-2> y <root-3>");
        assert_eq!(r.text(r"/a/b C:\x"), r"/a/b C:\x");
    }

    /// A secret that is one plain word (a service name, a protocol) is
    /// matched only as a whole word; tokens and URLs anywhere.
    #[test]
    fn plain_word_secrets_are_whole_words() {
        let p = Private {
            secrets: vec![
                "irsync".into(),
                "otlp".into(),
                "grpc".into(),
                "Bearer abc".into(),
            ],
            ..Private::default()
        };
        let r = Redactor::new(&p);
        assert_eq!(r.text("/usr/bin/irsync"), "/usr/bin/<set>");
        assert_eq!(
            r.text("irsync-cli 0.5.0 /usr/bin/irsyncd otlp_grpc grpc"),
            "irsync-cli 0.5.0 /usr/bin/irsyncd otlp_grpc <set>"
        );
        assert_eq!(r.text("hdr=Bearer abcdef"), "hdr=<set>def");
    }

    /// An index hash has the same stand-in in free text as in the index
    /// group.
    #[test]
    fn index_hash_in_text() {
        let r = Redactor::new(&private());
        assert_eq!(
            r.text("cannot open /s/index/0123abcd0123abcd.v2.sqlite: locked"),
            "cannot open /s/index/index-1.v2.sqlite: locked"
        );
    }

    /// Windows' long paths (`\\?\C:\...`) still start with the home.
    #[test]
    fn home_after_long_path_prefix() {
        let p = Private {
            home: Some(r"C:\Users\alice".into()),
            ..Private::default()
        };
        let r = Redactor::new(&p);
        assert_eq!(r.text(r"\\?\C:\Users\alice\x"), r"\\?\~\x");
        assert_eq!(r.text(r"C:\Users\alice\x"), r"~\x");
        // Not where a path starts.
        assert_eq!(r.text(r"D:\C:\Users\alice"), r"D:\C:\Users\alice");
    }

    /// Run as root, uid 0 must not eat the zeros of a version, an address
    /// or a count; nor a short number recorded as a secret.
    #[test]
    fn numbers_stay_whole() {
        let p = Private {
            uid: Some("0".into()),
            secrets: vec!["7".into()],
            ..Private::default()
        };
        let r = Redactor::new(&p);
        assert_eq!(
            r.text("0.5.0 10.0.0.1 gui/0 uid 0 v7 7.1 x 7"),
            "0.5.0 10.0.0.1 gui/<uid> uid <uid> v7 7.1 x <set>"
        );
    }

    #[test]
    fn roots_before_home() {
        let r = Redactor::new(&private());
        assert_eq!(r.text("/home/alice/pics/2024"), "<root-1>/2024");
        assert_eq!(r.text("root /srv/data"), "root <root-2>");
        assert_eq!(r.text("/home/alice/pic"), "~/pic");
    }

    #[test]
    fn same_value_same_standin_everywhere() {
        let r = Redactor::new(&private());
        let n = Node::map()
            .with("config", config(&[("servers.pi.endpoint_id", ID.into())]))
            .with("service", Node::map().with("error", "cannot reach pi"));
        let out = r.node(&n);
        let (key, value) = value_of(out.get("config").unwrap(), 0);
        assert_eq!(key, "servers.server-2.endpoint_id");
        assert_eq!(value, &Node::from("c3a4ec5a…"));
        assert_eq!(
            out.get("service").and_then(|s| s.get("error")),
            Some(&Node::from("cannot reach server-2"))
        );
    }

    #[test]
    fn config_values_hidden_unless_known() {
        let r = Redactor::new(&private());
        let out = r.node(&config(&[
            ("servers.nas.address", Node::List(vec!["1.2.3.4:5".into()])),
            ("exports.photos.read_only", true.into()),
            ("clients.laptop.admin", "rw".into()),
            ("foo", "bar".into()),
            ("defaults.parallel", 4i64.into()),
            ("exports.photos.path", "/home/alice/pics".into()),
            ("exports.photos.rw", Node::List(vec!["laptop".into()])),
            ("daemon.congestion", "bbr".into()),
            ("defaults.relay", "https://relay.example/".into()),
            ("exports.\"other one\".path", "/x".into()),
        ]));
        let want: [(&str, Node); 10] = [
            ("servers.server-1.address", Node::List(vec!["<set>".into()])),
            ("exports.export-1.read_only", true.into()),
            ("clients.client-1.admin", "rw".into()),
            ("foo", "<set>".into()),
            ("defaults.parallel", 4i64.into()),
            ("exports.export-1.path", "<root-1>".into()),
            ("exports.export-1.rw", Node::List(vec!["client-1".into()])),
            ("daemon.congestion", "bbr".into()),
            ("defaults.relay", "<set>".into()),
            ("exports.\"other one\".path", "<set>".into()),
        ];
        for (i, (key, value)) in want.iter().enumerate() {
            assert_eq!(value_of(&out, i), (*key, value), "entry {i}");
        }
        assert_eq!(
            out.get("path"),
            Some(&Node::from("~/.config/irsync/config.toml"))
        );
    }

    #[test]
    fn kept_key_with_odd_value_is_still_hidden() {
        let r = Redactor::new(&private());
        let out = r.node(&config(&[("clients.laptop.admin", "my secret".into())]));
        assert_eq!(value_of(&out, 0).1, &Node::from("<set>"));
    }

    #[test]
    fn config_error_keeps_position_only() {
        let r = Redactor::new(&private());
        let cases = [
            (
                "TOML parse error at line 3, column 9\n  |\n3 | x = hunter2\n  |",
                Node::from("line 3, column 9"),
            ),
            (
                "/home/alice/.config/irsync/config.toml:7: unknown client \"zed\"",
                Node::from("line 7"),
            ),
            ("cannot read: hunter2", Node::from("<hidden>")),
            ("", Node::from("<hidden>")),
        ];
        for (error, want) in cases {
            let out = r.node(&config(&[]).with("error", error));
            assert_eq!(out.get("error"), Some(&want), "for {error:?}");
        }
        // With the kind the facts found, the kind stays beside the place.
        let cases = [
            (
                "/home/alice/.config/irsync/config.toml:7: unknown key \"zed\"",
                "unknown key",
                "unknown key at line 7",
            ),
            (
                "TOML parse error at line 3, column 9\n3 | x = hunter2",
                "TOML syntax",
                "TOML syntax at line 3, column 9",
            ),
            (
                "/home/alice/x.toml: open to others; run: chmod 600 /home/alice/x.toml",
                "open to other users",
                "open to other users",
            ),
            ("reading /x: denied", "other", "other"),
            // A kind that is not one of irsync's is not trusted.
            ("reading /x: denied", "alice", "<hidden>"),
        ];
        for (error, kind, want) in cases {
            let n = config(&[]).with("error", error).with("error_kind", kind);
            let out = r.node(&n);
            assert_eq!(out.get("error"), Some(&Node::from(want)), "for {error:?}");
            let kept = if want == "<hidden>" { "<user>" } else { kind };
            assert_eq!(out.get("error_kind"), Some(&Node::from(kept)), "{error:?}");
        }
        // An error outside the config group is free text.
        let n = Node::map().with("error", "line 1 in /home/alice/x");
        assert_eq!(r.node(&n).get("error"), Some(&Node::from("line 1 in ~/x")));
    }

    #[test]
    fn public_key_is_hidden() {
        let r = Redactor::new(&private());
        let n = Node::map()
            .with("public_key", "ssh-ed25519 AAAA alice@box")
            .with("other", Node::map().with("public_key", Node::Null));
        let out = r.node(&n);
        assert_eq!(out.get("public_key"), Some(&Node::from("<hidden>")));
        assert_eq!(
            out.get("other").and_then(|o| o.get("public_key")),
            Some(&Node::Null)
        );
    }

    #[test]
    fn index_files_are_numbered() {
        let r = Redactor::new(&private());
        let file = |name: &str, schema: i64| {
            Node::map()
                .with("name", name)
                .with("schema", schema)
                .with("root", "/home/alice/pics")
        };
        let n = Node::map()
            .with("dir", "/home/alice/.local/state/irsync/index")
            .with(
                "files",
                Node::List(vec![
                    file("0123abcd0123abcd.sqlite", 1),
                    file("0123abcd0123abcd.v3.sqlite", 3),
                ]),
            );
        let out = r.node(&n);
        let Some(Node::List(files)) = out.get("files") else {
            panic!("no files")
        };
        assert_eq!(files[0].get("name"), Some(&Node::from("index-1.v1.sqlite")));
        // Both files are of one root: one hash, one number.
        assert_eq!(files[1].get("name"), Some(&Node::from("index-1.v3.sqlite")));
        assert_eq!(files[1].get("root"), Some(&Node::from("<root-1>")));
        assert_eq!(
            out.get("dir"),
            Some(&Node::from("~/.local/state/irsync/index"))
        );
    }

    /// A stand-in, once put in, is never matched again: a server called
    /// `set`, `root` or `user` leaves `<set>`, `<root-1>` and `<user>` be.
    #[test]
    fn standins_are_not_replaced_again() {
        let p = Private {
            user: Some("bob".into()),
            names: vec![
                (NameKind::Server, "set".into()),
                (NameKind::Server, "root".into()),
                (NameKind::Server, "user".into()),
                (NameKind::Server, "server".into()),
            ],
            roots: vec!["/srv/x".into()],
            secrets: vec!["hunter2".into()],
            ..Private::default()
        };
        let r = Redactor::new(&p);
        assert_eq!(
            r.text("hunter2 /srv/x bob set root user server"),
            "<set> <root-1> <user> server-1 server-2 server-3 server-4"
        );
    }

    /// A shorter value never cuts into a longer one first, so no part of
    /// the longer one is left showing.
    #[test]
    fn longer_values_first() {
        let p = Private {
            user: Some("alice".into()),
            names: vec![(NameKind::Server, "box".into())],
            secrets: vec!["alice@box.example".into()],
            ..Private::default()
        };
        let r = Redactor::new(&p);
        assert_eq!(r.text("ssh alice@box.example"), "ssh <set>");
    }

    #[test]
    fn matching_ignores_ascii_case() {
        let r = Redactor::new(&private());
        assert_eq!(r.text("BOX\\Alice NAS"), "<host>\\<user> server-1");
    }

    #[test]
    fn plain_values_are_kept() {
        let r = Redactor::new(&private());
        let n = Node::map()
            .with("size", 12i64)
            .with("exists", false)
            .with("none", Node::Null)
            .with("os", "linux");
        assert_eq!(r.node(&n), n);
        assert_eq!(r.text(""), "");
    }

    #[test]
    #[cfg(unix)]
    fn non_utf8_path_does_not_panic() {
        let p = Private {
            home: Some("/h".into()),
            ..Private::default()
        };
        let r = Redactor::new(&p);
        let os = irsync_engine::platform::bytes_to_os(b"/h/\xff/x").unwrap();
        let out = r.node(&Node::path(std::path::Path::new(&os)));
        assert_eq!(out, Node::from("~/\u{fffd}/x"));
    }

    #[test]
    fn passphrase_marker_untouched() {
        let p = Private {
            names: vec![(NameKind::Server, "set".into())],
            ..private()
        };
        let r = Redactor::new(&p);
        let var = |name: &str, value: Node| Node::map().with("name", name).with("value", value);
        let n = Node::map().with(
            "vars",
            Node::List(vec![
                var("IRSYNC_PASSPHRASE", "<set>".into()),
                var("IRSYNC_RSH", "ssh -l alice".into()),
                var("IRSYNC_PASSPHRASE", Node::Null),
            ]),
        );
        let out = r.node(&n);
        let Some(Node::List(vars)) = out.get("vars") else {
            panic!("no vars")
        };
        assert_eq!(vars[0].get("value"), Some(&Node::from("<set>")));
        assert_eq!(vars[1].get("value"), Some(&Node::from("<set>")));
        assert_eq!(vars[2].get("value"), Some(&Node::Null));
    }
}
