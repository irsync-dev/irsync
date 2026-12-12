//! The two forms of `show --debug`: the report as text and as JSON
//! (ADR-0042, "Gather, hide, print").

use std::fmt::Write;

use super::facts::Facts;
use super::node::Node;
use super::redact::Redactor;

/// The JSON's `format`: raised when a field changes meaning or goes away.
const FORMAT: i64 = 1;

/// The whole report: every group, in the order it is printed.
pub fn report(f: &Facts) -> Node {
    Node::map()
        .with("irsync", f.build().clone())
        .with("binary", f.binary().clone())
        .with("path", f.path_hits().clone())
        .with("config", f.config_file().clone())
        .with("client identity", f.client_identity().clone())
        .with("daemon identity", f.daemon_identity().clone())
        .with("state", f.state().clone())
        .with("daemon", f.daemon().clone())
        .with("service", f.service().clone())
        .with("index", f.index().clone())
        .with("environment", f.env().clone())
        .with("system", f.system().clone())
}

/// The report with every group hidden. The group names are irsync's own
/// words, so they stay as they are: a server called `client` must not
/// rename the heading `client identity`.
pub fn hide(n: &Node, r: &Redactor) -> Node {
    match n {
        Node::Map(groups) => {
            Node::Map(groups.iter().map(|(k, v)| (k.clone(), r.node(v))).collect())
        }
        other => r.node(other),
    }
}

/// The report as text: a heading per group, as `show` has, then
/// `  label: value` lines; a nested map or a list of maps is a block
/// indented two more.
pub fn human(n: &Node) -> String {
    let mut out = String::new();
    match n {
        Node::Map(groups) => {
            for (k, v) in groups {
                entry(&mut out, 0, k, v);
            }
        }
        other => {
            let _ = writeln!(out, "{}", inline(other));
        }
    }
    out
}

/// The report as JSON, pretty: `format` and `redacted` first, then the
/// groups.
pub fn json(n: &Node, redacted: bool) -> String {
    let mut top = vec![
        ("format".to_string(), Node::Int(FORMAT)),
        ("redacted".to_string(), Node::Bool(redacted)),
    ];
    match n {
        Node::Map(groups) => top.extend(groups.iter().cloned()),
        other => top.push(("report".to_string(), other.clone())),
    }
    serde_json::to_string_pretty(&Node::Map(top)).expect("a Node always serializes")
}

/// `key: value` at `indent`, or `key:` and a block below it.
fn entry(out: &mut String, indent: usize, key: &str, v: &Node) {
    let pad = " ".repeat(indent);
    match v {
        Node::Map(m) if !m.is_empty() => {
            let _ = writeln!(out, "{pad}{key}:");
            for (k, v) in m {
                entry(out, indent + 2, k, v);
            }
        }
        Node::List(items) if !items.iter().all(is_scalar) => {
            let _ = writeln!(out, "{pad}{key}:");
            for item in items {
                list_item(out, indent + 2, item);
            }
        }
        _ => {
            // A value of several lines (an error) keeps them under its label.
            let text = inline(v).replace('\n', &format!("\n{pad}  "));
            let _ = writeln!(out, "{pad}{key}: {text}");
        }
    }
}

/// One item of a list: a `{key, value}` or `{name, value}` map as
/// `key: value`; another map as a block marked `- `; anything else as
/// `- value`.
fn list_item(out: &mut String, indent: usize, item: &Node) {
    if let Some((k, v)) = pair(item) {
        return entry(out, indent, k, v);
    }
    let pad = " ".repeat(indent);
    match item {
        Node::Map(m) if !m.is_empty() => {
            let mut block = String::new();
            for (k, v) in m {
                entry(&mut block, indent + 2, k, v);
            }
            // The block's first line gets `- ` in place of its last two
            // spaces of indent.
            let _ = write!(out, "{pad}- {}", &block[indent + 2..]);
        }
        _ => {
            let _ = writeln!(out, "{pad}- {}", inline(item));
        }
    }
}

/// The label and value of a `{key, value}` or `{name, value}` map: the
/// config's keys and the environment's variables.
fn pair(n: &Node) -> Option<(&str, &Node)> {
    let Node::Map(m) = n else {
        return None;
    };
    match m.as_slice() {
        [(label, Node::Str(k)), (value, v)]
            if (label == "key" || label == "name") && value == "value" =>
        {
            Some((k.as_str(), v))
        }
        _ => None,
    }
}

fn is_scalar(n: &Node) -> bool {
    !matches!(n, Node::List(_) | Node::Map(_))
}

/// A value on one line: `none` for nothing or an empty list, a list of
/// plain values in brackets, `""` for an empty string.
fn inline(n: &Node) -> String {
    match n {
        Node::Null => "none".to_string(),
        Node::Bool(b) => b.to_string(),
        Node::Int(i) => i.to_string(),
        Node::Str(s) if s.is_empty() => "\"\"".to_string(),
        Node::Str(s) => s.clone(),
        Node::List(l) if l.is_empty() => "none".to_string(),
        Node::Map(m) if m.is_empty() => "none".to_string(),
        Node::List(l) => {
            let items: Vec<String> = l.iter().map(inline).collect();
            format!("[{}]", items.join(", "))
        }
        Node::Map(_) => serde_json::to_string(n).expect("a Node always serializes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::FilesArgs;

    /// A config file with `text` in a temp folder, and the flags naming it.
    fn setup(text: &str) -> (tempfile::TempDir, FilesArgs) {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("irsync.toml");
        std::fs::write(&config, text).unwrap();
        let files = FilesArgs {
            config: Some(config),
            passphrase_file: None,
            identity: None,
        };
        (tmp, files)
    }

    /// A config with a server and an export, and a state folder that
    /// does not exist, so there is no index.
    fn config_text(tmp: &std::path::Path) -> String {
        let data = tmp.join("data");
        std::fs::create_dir(&data).unwrap();
        format!(
            "unsafe_config_allowed = true\nstate_dir = '{}'\n\n\
             [servers.nasbox7]\nendpoint_id = '{}'\naddress = ['192.0.2.7:4433']\n\n\
             [exports.photoset9]\npath = '{}'\n",
            tmp.join("no-such-state").display(),
            id(),
            data.display(),
        )
    }

    fn id() -> String {
        iroh::SecretKey::from_bytes(&[7; 32]).public().to_string()
    }

    fn group_names(n: &Node) -> Vec<&str> {
        match n {
            Node::Map(m) => m.iter().map(|(k, _)| k.as_str()).collect(),
            other => panic!("not a map: {other:?}"),
        }
    }

    #[test]
    fn human_prints_headings_and_nested_blocks() {
        let n = Node::map()
            .with(
                "irsync",
                Node::map()
                    .with("version", "1.0")
                    .with("dirty", false)
                    .with("empty", ""),
            )
            .with(
                "index",
                Node::map().with("dir", "/s/index").with(
                    "files",
                    Node::List(vec![
                        Node::map()
                            .with("name", "a.sqlite")
                            .with("size", 10i64)
                            .with("rows", Node::map().with("entries", 3i64)),
                        Node::map().with("name", "b").with("size", Node::Null),
                    ]),
                ),
            )
            .with(
                "config",
                Node::map().with(
                    "keys",
                    Node::List(vec![
                        Node::map()
                            .with("key", "servers.nas.address")
                            .with("value", "<set>"),
                        Node::map().with("key", "exports.photos.rw").with(
                            "value",
                            Node::List(vec!["client-1".into(), "client-2".into()]),
                        ),
                    ]),
                ),
            )
            .with(
                "environment",
                Node::map().with(
                    "vars",
                    Node::List(vec![
                        Node::map().with("name", "RUST_LOG").with("value", "debug"),
                        Node::map().with("name", "HOME").with("value", Node::Null),
                    ]),
                ),
            )
            .with("path", Node::map().with("hits", Node::List(Vec::new())));
        let want = "\
irsync:
  version: 1.0
  dirty: false
  empty: \"\"
index:
  dir: /s/index
  files:
    - name: a.sqlite
      size: 10
      rows:
        entries: 3
    - name: b
      size: none
config:
  keys:
    servers.nas.address: <set>
    exports.photos.rw: [client-1, client-2]
environment:
  vars:
    RUST_LOG: debug
    HOME: none
path:
  hits: none
";
        assert_eq!(human(&n), want);
    }

    #[test]
    fn json_starts_with_format_and_redacted() {
        let n = Node::map()
            .with("irsync", Node::map().with("version", "1.0"))
            .with("system", Node::map().with("os", "linux"));
        for redacted in [true, false] {
            let text = json(&n, redacted);
            let v: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(v["format"], 1);
            assert_eq!(v["redacted"], redacted);
            assert_eq!(v["irsync"]["version"], "1.0");
            assert_eq!(v["system"]["os"], "linux");
            // The raw text has them first, in this order.
            let format = text.find("\"format\"").unwrap();
            let red = text.find("\"redacted\"").unwrap();
            let irsync = text.find("\"irsync\"").unwrap();
            assert!(format < red && red < irsync, "{text}");
            assert!(text.contains('\n'), "pretty: {text}");
        }
    }

    #[test]
    fn groups_in_order() {
        let (tmp, files) = setup("");
        std::fs::write(files.config.as_ref().unwrap(), config_text(tmp.path())).unwrap();
        let facts = Facts::with_env(&files, Vec::new());
        assert_eq!(
            group_names(&report(&facts)),
            [
                "irsync",
                "binary",
                "path",
                "config",
                "client identity",
                "daemon identity",
                "state",
                "daemon",
                "service",
                "index",
                "environment",
                "system",
            ]
        );
    }

    /// `Redactor::node` finds the config group by its `parses` and `keys`
    /// fields. Hiding the real report must give config values their own
    /// rule (`<set>`), not only the free-text one; renaming the fields
    /// would break that, and this fails then.
    #[test]
    fn hiding_the_report_reaches_the_config_rules() {
        let (tmp, files) = setup("");
        std::fs::write(files.config.as_ref().unwrap(), config_text(tmp.path())).unwrap();
        let facts = Facts::with_env(&files, Vec::new());
        let n = report(&facts);
        let hidden = hide(&n, &Redactor::new(&facts.private()));
        let Some(Node::List(keys)) = hidden.get("config").and_then(|c| c.get("keys")) else {
            panic!("no config keys in {hidden:?}");
        };
        let value = |key: &str| {
            keys.iter()
                .find(|k| k.get("key") == Some(&Node::Str(key.into())))
                .and_then(|k| k.get("value"))
                .unwrap_or_else(|| panic!("no {key} in {keys:?}"))
        };
        assert_eq!(
            value("servers.server-1.address"),
            &Node::List(vec!["<set>".into()])
        );
        assert_eq!(value("unsafe_config_allowed"), &Node::Bool(true));
        assert_eq!(
            value("exports.export-1.path"),
            &Node::Str("<root-1>".into())
        );
        let text = human(&hidden);
        for private in ["192.0.2.7", "nasbox7", "photoset9", &id()] {
            assert!(!text.contains(private), "{private} in\n{text}");
        }
    }
}
