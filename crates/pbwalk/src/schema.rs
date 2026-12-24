//! The message definitions, read from `.proto` files at startup.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context};
use prost_reflect::{DescriptorPool, MessageDescriptor};

/// A set of message definitions.
pub struct Schema {
    pool: DescriptorPool,
}

impl Schema {
    /// The definitions in an encoded `FileDescriptorSet`, for a caller that
    /// has its `.proto` files compiled in.
    pub fn from_descriptor_set(bytes: &[u8]) -> anyhow::Result<Schema> {
        let pool = DescriptorPool::decode(bytes).context("not a valid descriptor set")?;
        Ok(Schema { pool })
    }

    /// Every `.proto` file under each directory, each directory an include root.
    pub fn from_dirs(dirs: &[PathBuf]) -> anyhow::Result<Schema> {
        let mut files = Vec::new();
        for dir in dirs {
            let before = files.len();
            find_protos(dir, &mut files)?;
            if files.len() == before {
                bail!("{}: no .proto files", dir.display());
            }
        }
        let fds = protox::compile(&files, dirs).map_err(|e| anyhow!("{e:?}"))?;
        let pool = DescriptorPool::from_file_descriptor_set(fds)
            .context("the .proto files do not form a valid set")?;
        Ok(Schema { pool })
    }

    /// The message type with this full name, such as `irsync.v1.Hello`.
    pub fn message(&self, full_name: &str) -> anyhow::Result<MessageDescriptor> {
        self.pool
            .get_message_by_name(full_name)
            .ok_or_else(|| anyhow!("no message type named {full_name}"))
    }
}

/// Every `.proto` file under `dir`, in a stable order.
fn find_protos(dir: &Path, files: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    let mut entries = std::fs::read_dir(dir)
        .with_context(|| format!("{}: cannot read the directory", dir.display()))?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()
        .with_context(|| format!("{}: cannot read the directory", dir.display()))?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            find_protos(&path, files)?;
        } else if path.extension().is_some_and(|x| x == "proto") {
            files.push(path);
        }
    }
    Ok(())
}

/// The folder with this crate's copy of irsync's `.proto` files, for the
/// tests. Nothing checks that it matches the protos in `irsync-proto`: when
/// a protocol change breaks a test, copy them again.
#[cfg(test)]
pub(crate) const TEST_PROTOS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/proto");

/// The definitions in [`TEST_PROTOS`], read once per process.
#[cfg(test)]
pub(crate) fn test_schema() -> &'static Schema {
    static SCHEMA: std::sync::OnceLock<Schema> = std::sync::OnceLock::new();
    SCHEMA.get_or_init(|| Schema::from_dirs(&[PathBuf::from(TEST_PROTOS)]).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_dirs_loads_the_protos() {
        let schema = Schema::from_dirs(&[PathBuf::from(TEST_PROTOS)]).unwrap();
        for name in ["irsync.capture.v1.Record", "irsync.v1.Hello"] {
            assert_eq!(schema.message(name).unwrap().full_name(), name);
        }
    }

    #[test]
    fn from_descriptor_set_loads_the_protos() {
        let schema = Schema::from_descriptor_set(irsync_proto::FILE_DESCRIPTOR_SET).unwrap();
        assert!(schema.message("irsync.capture.v1.Record").is_ok());
        assert!(Schema::from_descriptor_set(b"junk").is_err());
    }

    #[test]
    fn unknown_type_names_the_type() {
        let err = test_schema().message("no.such.Type").unwrap_err();
        assert!(err.to_string().contains("no.such.Type"), "{err}");
    }

    #[test]
    fn empty_dir_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = Schema::from_dirs(&[dir.path().to_path_buf()])
            .err()
            .unwrap();
        let text = format!("{err:#}");
        assert!(text.contains(&dir.path().display().to_string()), "{text}");
        assert!(text.contains("no .proto files"), "{text}");
    }

    #[test]
    fn syntax_error_names_the_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("bad.proto"),
            "syntax = \"proto3\";\nmessage {\n",
        )
        .unwrap();
        let err = Schema::from_dirs(&[dir.path().to_path_buf()])
            .err()
            .unwrap();
        let text = format!("{err:#}");
        assert!(text.contains("bad.proto"), "{text}");
    }
}
