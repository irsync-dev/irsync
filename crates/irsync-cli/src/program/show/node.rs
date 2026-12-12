//! A small ordered tree of values: what `show --debug` gathers, before it is
//! hidden and printed. A map keeps the order it was built in, in the text
//! output and in the JSON alike.

use std::path::Path;

use serde::ser::{SerializeMap, SerializeSeq};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    List(Vec<Node>),
    /// Keys in the order they were added.
    Map(Vec<(String, Node)>),
}

impl Node {
    /// An empty map.
    pub fn map() -> Node {
        Node::Map(Vec::new())
    }

    /// This map with `key` set to `v`, added last.
    ///
    /// # Panics
    ///
    /// When `self` is not a map: a mistake in the code that builds it.
    pub fn with(self, key: &str, v: impl Into<Node>) -> Node {
        match self {
            Node::Map(mut m) => {
                m.push((key.to_string(), v.into()));
                Node::Map(m)
            }
            other => panic!("Node::with({key:?}) on {other:?}, not a map"),
        }
    }

    /// The value of `key`, when this is a map that has it.
    pub fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Node::Map(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// A path as text; a part that is not valid Unicode shows as `�`.
    pub fn path(p: &Path) -> Node {
        Node::Str(p.to_string_lossy().into_owned())
    }
}

impl From<bool> for Node {
    fn from(v: bool) -> Node {
        Node::Bool(v)
    }
}

impl From<i64> for Node {
    fn from(v: i64) -> Node {
        Node::Int(v)
    }
}

impl From<u64> for Node {
    /// A count; one past `i64::MAX` cannot happen in practice and shows as
    /// `i64::MAX`.
    fn from(v: u64) -> Node {
        Node::Int(i64::try_from(v).unwrap_or(i64::MAX))
    }
}

impl From<&str> for Node {
    fn from(v: &str) -> Node {
        Node::Str(v.to_string())
    }
}

impl From<String> for Node {
    fn from(v: String) -> Node {
        Node::Str(v)
    }
}

impl From<Vec<Node>> for Node {
    fn from(v: Vec<Node>) -> Node {
        Node::List(v)
    }
}

impl<T: Into<Node>> From<Option<T>> for Node {
    fn from(v: Option<T>) -> Node {
        v.map_or(Node::Null, Into::into)
    }
}

impl serde::Serialize for Node {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Node::Null => s.serialize_unit(),
            Node::Bool(b) => s.serialize_bool(*b),
            Node::Int(i) => s.serialize_i64(*i),
            Node::Str(t) => s.serialize_str(t),
            Node::List(items) => {
                let mut seq = s.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Node::Map(entries) => {
                let mut map = s.serialize_map(Some(entries.len()))?;
                for (k, v) in entries {
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A map is written in the order it was built, not sorted.
    #[test]
    fn json_keeps_map_order() {
        let n = Node::map()
            .with("zeta", 1i64)
            .with("alpha", Node::List(vec![true.into(), Node::Null]))
            .with("mid", Some("x"))
            .with("none", None::<String>);
        assert_eq!(
            serde_json::to_string(&n).unwrap(),
            r#"{"zeta":1,"alpha":[true,null],"mid":"x","none":null}"#
        );
        assert_eq!(n.get("mid"), Some(&Node::Str("x".into())));
        assert_eq!(n.get("nope"), None);
    }
}
