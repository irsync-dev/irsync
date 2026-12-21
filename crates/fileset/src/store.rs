//! Storage abstraction over the manifest database.

pub mod fjall;
mod record;
pub mod redb;
pub mod sqlite;

use crate::model::Entry;
use crate::platform::Platform;
use std::path::{Path, PathBuf};

pub const SQLITE_NAME: &str = ".fileset.sqlite";
pub const FJALL_NAME: &str = ".fileset.fjall";
pub const REDB_NAME: &str = ".fileset.redb";
/// The names a manifest at the root of a tree can have, with the backend each one means.
pub const NAMES: [(&str, Backend); 3] = [
    (SQLITE_NAME, Backend::Sqlite),
    (FJALL_NAME, Backend::Fjall),
    (REDB_NAME, Backend::Redb),
];
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backend {
    Sqlite,
    Fjall,
    Redb,
}

impl Backend {
    /// The name of a manifest of this backend at the root of its tree.
    pub fn file_name(self) -> &'static str {
        match self {
            Backend::Sqlite => SQLITE_NAME,
            Backend::Fjall => FJALL_NAME,
            Backend::Redb => REDB_NAME,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpenMode {
    Create,
    ReadWrite,
    ReadOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub schema_version: u32,
    pub generation: u64,
    pub tool_version: String,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub updated_at: i64,
    /// Being created by an `init` that has not finished; such a manifest holds nothing
    /// worth keeping.
    pub unfinished: bool,
    /// The platform family that made the manifest.
    pub platform: Platform,
}

/// Lookups that several threads can share while the store stays open for writing.
pub trait Reader: Send + Sync {
    /// The entry as last committed, as [`Store::get`] returns it.
    fn get(&self, path: &[u8]) -> anyhow::Result<Option<Entry>>;
    /// The entries at `paths`, in order, read together.
    fn get_many(&self, paths: &[&[u8]]) -> anyhow::Result<Vec<Option<Entry>>> {
        paths.iter().map(|p| self.get(p)).collect()
    }
}

pub trait Store: Send {
    fn meta(&self) -> anyhow::Result<Meta>;
    fn get(&self, path: &[u8]) -> anyhow::Result<Option<Entry>>;
    /// A [`Reader`] over this store, to be dropped before `close`.
    fn reader(&self) -> anyhow::Result<Box<dyn Reader>>;
    /// Visits every entry in byte-wise key order.
    fn for_each(
        &self,
        f: &mut dyn FnMut(&[u8], &Entry) -> anyhow::Result<()>,
    ) -> anyhow::Result<()>;
    /// Atomic upsert of all items (xattrs replaced wholesale).
    fn put_batch(&mut self, items: &[(Vec<u8>, Entry)]) -> anyhow::Result<()>;
    /// Deletes every entry whose path `keep` rejects. Returns count deleted.
    fn sweep(&mut self, keep: &dyn Fn(&[u8]) -> bool) -> anyhow::Result<u64>;
    fn set_meta(&mut self, meta: &Meta) -> anyhow::Result<()>;
    /// Gives back the space that earlier writes freed, in a store that would otherwise
    /// keep it. Called after the last write of an `init` or `update`, with every reader
    /// dropped. The other stores do nothing.
    fn compact(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
    /// Flush, checkpoint, release. Must be called at the end of a successful update.
    /// Returns a note for the user when the release was incomplete but harmless.
    fn close(self: Box<Self>) -> anyhow::Result<Option<String>>;
}

/// The platform a manifest names in its meta table. Any value other than exactly `unix` or
/// `windows` is refused.
pub(crate) fn parse_platform(value: &str) -> anyhow::Result<Platform> {
    Platform::parse(value)
        .ok_or_else(|| anyhow::anyhow!("manifest platform '{value}' is not known to this fileset"))
}

/// The `unfinished` value of the meta table: `1` while an `init` runs, `0` after.
pub(crate) fn unfinished_text(unfinished: bool) -> &'static str {
    if unfinished {
        "1"
    } else {
        "0"
    }
}

/// The `unfinished` value [`unfinished_text`] wrote; anything else is refused.
pub(crate) fn parse_unfinished(value: &str) -> anyhow::Result<bool> {
    match value {
        "1" => Ok(true),
        "0" => Ok(false),
        v => anyhow::bail!("manifest meta key 'unfinished' is '{v}', not 0 or 1"),
    }
}

/// Applies the schema-version policy shared by all backends.
pub(crate) fn check_schema(meta: &Meta, mode: OpenMode) -> anyhow::Result<()> {
    if meta.schema_version > SCHEMA_VERSION {
        anyhow::bail!(
            "manifest schema version {} is newer than this tool supports ({}); upgrade fileset",
            meta.schema_version,
            SCHEMA_VERSION
        );
    }
    if mode == OpenMode::ReadOnly && meta.schema_version < SCHEMA_VERSION {
        anyhow::bail!(
            "manifest schema version {} is older than {}; run 'fileset update' to migrate it",
            meta.schema_version,
            SCHEMA_VERSION
        );
    }
    Ok(())
}

/// What `init`, `update`, `check` and `list` ask of the manifest's seal: a BLAKE3 digest
/// of the whole file, kept in a trailer at its end (redblue, ADR-0064-sealed-manifests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SealOpts {
    /// `--no-seal`: leave the manifest unsealed when this run closes it.
    pub no_seal: bool,
    /// `--require-seal`: refuse a manifest whose seal is missing or does not match, before
    /// anything is read or unsealed, instead of warning about it.
    pub require: bool,
}

/// What an open found about the seal of the manifest it opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seal {
    /// The manifest was created by this open.
    New,
    /// The seal matches the file.
    Intact,
    /// The manifest has no seal.
    Missing,
    /// The seal does not match: the file changed after it was sealed.
    Broken,
    /// This kind of manifest is not sealed (fjall, and SQLite for now).
    NotSealable,
}

impl Seal {
    /// The warning an open with this finding deserves, if any.
    pub fn warning(self, path: &Path) -> Option<String> {
        match self {
            Seal::Missing => Some(format!(
                "{} is not sealed, so damage to it cannot be found: it was written with \
                 --no-seal, or by a run that did not finish",
                path.display()
            )),
            Seal::Broken => Some(format!(
                "{}: the manifest is damaged: it changed after it was sealed",
                path.display()
            )),
            Seal::New | Seal::Intact | Seal::NotSealable => None,
        }
    }
}

/// An open store, and what the open found about its seal.
pub struct Opened {
    pub store: Box<dyn Store>,
    pub seal: Seal,
}

/// Opens the manifest at `path`, sealed as `seal` asks.
pub fn open_sealed(
    path: &Path,
    backend: Backend,
    mode: OpenMode,
    seal: SealOpts,
) -> anyhow::Result<Opened> {
    // Refused before the store is opened: nothing is read.
    let refuse = |kind: &str| {
        anyhow::anyhow!(
            "{} cannot be sealed ({kind} manifests are not), and --require-seal asks for a seal",
            path.display()
        )
    };
    let unsealable = |store: Box<dyn Store>| Opened {
        store,
        seal: Seal::NotSealable,
    };
    let required = seal.require && mode != OpenMode::Create;
    match backend {
        Backend::Fjall if required => Err(refuse("fjall")),
        Backend::Fjall => Ok(unsealable(Box::new(fjall::FjallStore::open(path, mode)?))),
        Backend::Sqlite => {
            let (store, found) = sqlite::SqliteStore::open_sealed(path, mode, seal)?;
            Ok(Opened {
                store: Box::new(store),
                seal: found,
            })
        }
        Backend::Redb => {
            let (store, found) = redb::RedbStore::open_sealed(path, mode, seal)?;
            Ok(Opened {
                store: Box::new(store),
                seal: found,
            })
        }
    }
}

/// Whether the file at `path` ends in a seal, or in something like one. Reads only its end.
pub fn is_sealed(path: &Path) -> bool {
    std::fs::File::open(path)
        .ok()
        .and_then(|f| redblue::inspect_file(&f).ok())
        .is_some_and(|i| i != redblue::Inspection::NotSealed)
}

/// Checks the seal of the manifest file at `path`, which reads all of it. Without
/// `require`, a seal that is missing or does not match is a finding for the caller to warn
/// about; with it, an error. A seal that is itself damaged, or comes from a newer redblue,
/// is an error either way: where the database ends is then not known.
pub(crate) fn check_seal(path: &Path, require: bool) -> anyhow::Result<Seal> {
    use redblue::Status;
    let status = redblue::verify(path)
        .map_err(|e| anyhow::anyhow!("reading the seal of {}: {e}", path.display()))?;
    let p = path.display();
    match status {
        Status::Valid => Ok(Seal::Intact),
        Status::Corrupt if !require => Ok(Seal::Broken),
        Status::NotSealed if !require => Ok(Seal::Missing),
        Status::Corrupt => anyhow::bail!(
            "{p}: the manifest is damaged: it changed after it was sealed, and --require-seal \
             refuses it"
        ),
        Status::NotSealed => anyhow::bail!("{p} is not sealed, and --require-seal asks for a seal"),
        Status::DamagedSeal => anyhow::bail!(
            "{p}: the manifest is damaged: its seal is damaged, so where its database ends is \
             not known"
        ),
        Status::UnsupportedVersion => {
            anyhow::bail!("{p} was sealed by a newer fileset; upgrade fileset to read it")
        }
    }
}

/// Opens the manifest at `path`, sealing what it writes, and keeps quiet about the seal.
/// For tests and for looking at a manifest; a command opens with [`open_sealed`] and says
/// what it found.
pub fn open(path: &Path, backend: Backend, mode: OpenMode) -> anyhow::Result<Box<dyn Store>> {
    open_sealed(path, backend, mode, SealOpts::default()).map(|o| o.store)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub backend: Backend,
    pub path: PathBuf,
    pub exists: bool,
}

/// Decides where the manifest lives and which backend it uses, without opening it.
/// `root` must already be canonical; `requested` is the `--store` value (init only);
/// `for_update` is true for init and update, which may create the manifest.
pub fn locate(
    root: &Path,
    manifest: Option<&Path>,
    requested: Option<Backend>,
    for_update: bool,
) -> anyhow::Result<Location> {
    if let Some(m) = manifest {
        // Existence is checked without following a final symlink (so a dangling link
        // still counts as present); the kind is read through it.
        if m.symlink_metadata().is_ok() {
            let md = std::fs::metadata(m)
                .map_err(|e| anyhow::anyhow!("cannot stat manifest {}: {e}", m.display()))?;
            let backend = if md.is_dir() {
                Backend::Fjall
            } else if md.is_file() {
                // A file is SQLite unless it starts the way a redb file does.
                if redb::is_redb_file(m) {
                    Backend::Redb
                } else {
                    Backend::Sqlite
                }
            } else {
                anyhow::bail!("manifest {} is neither a file nor a directory", m.display());
            };
            if requested.is_some_and(|r| r != backend) {
                anyhow::bail!(
                    "{} already exists, which conflicts with the requested --store backend",
                    m.display()
                );
            }
            return Ok(Location {
                backend,
                path: m.to_path_buf(),
                exists: true,
            });
        }
        if !for_update {
            anyhow::bail!("no manifest at {}", m.display());
        }
        return Ok(Location {
            backend: requested.unwrap_or(Backend::Sqlite),
            path: m.to_path_buf(),
            exists: false,
        });
    }
    let found: Vec<(&str, Backend)> = NAMES
        .into_iter()
        .filter(|(name, _)| root.join(name).symlink_metadata().is_ok())
        .collect();
    match found[..] {
        [(first, _), (second, _), ..] => anyhow::bail!(
            "both {first} and {second} exist in {}; use --manifest to choose one",
            root.display()
        ),
        [(name, backend)] => {
            let path = root.join(name);
            // A manifest found in the tree may have come with the tree. One
            // that is a symlink would have `update` write to a manifest
            // somewhere else; `--manifest` is the way to name one elsewhere.
            if path
                .symlink_metadata()
                .is_ok_and(|m| crate::platform::is_link(&m))
            {
                anyhow::bail!(
                    "{} is a symbolic link; a manifest inside the tree must be a real {}. \
                     Use --manifest to name a manifest elsewhere",
                    path.display(),
                    if backend == Backend::Fjall {
                        "directory"
                    } else {
                        "file"
                    }
                );
            }
            if requested.is_some_and(|r| r != backend) {
                anyhow::bail!(
                    "{} already exists, which conflicts with the requested --store backend",
                    path.display()
                );
            }
            Ok(Location {
                backend,
                path,
                exists: true,
            })
        }
        [] => {
            if !for_update {
                anyhow::bail!(
                    "no manifest found in {}: {}",
                    root.display(),
                    none_of_the_names()
                );
            }
            let backend = requested.unwrap_or(Backend::Sqlite);
            Ok(Location {
                backend,
                path: root.join(backend.file_name()),
                exists: false,
            })
        }
    }
}

/// "none of A, B or C exists", for a root that holds no manifest.
pub fn none_of_the_names() -> String {
    format!("none of {SQLITE_NAME}, {FJALL_NAME} or {REDB_NAME} exists")
}

/// The nearest manifest (see [`NAMES`]) in a proper ancestor of `root`, if
/// any: `root` would then be inside an existing fileset. `root` must be canonical so that
/// every ancestor is a real directory. Existence is checked without following symlinks.
pub fn enclosing_manifest(root: &Path) -> Option<PathBuf> {
    root.ancestors().skip(1).find_map(|dir| {
        NAMES
            .into_iter()
            .map(|(name, _)| dir.join(name))
            .find(|p| p.symlink_metadata().is_ok())
    })
}

/// Absolute manifest path if it lies inside `root` (so the walker can flag it), else None.
pub fn store_path_inside(root: &Path, loc: &Location) -> Option<PathBuf> {
    let abs = match (loc.path.parent(), loc.path.file_name()) {
        (Some(parent), Some(name)) => {
            let parent = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            match parent.canonicalize() {
                Ok(p) => p.join(name),
                Err(_) => loc.path.clone(),
            }
        }
        _ => loc.path.clone(),
    };
    abs.starts_with(root).then_some(abs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canon(d: &tempfile::TempDir) -> std::path::PathBuf {
        d.path().canonicalize().unwrap()
    }

    #[test]
    fn locate_defaults_to_sqlite_for_fresh_update() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        let loc = locate(&root, None, None, true).unwrap();
        assert_eq!(loc.backend, Backend::Sqlite);
        assert_eq!(loc.path, root.join(SQLITE_NAME));
        assert!(!loc.exists);
    }

    #[test]
    fn locate_check_without_manifest_errors() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        let err = locate(&root, None, None, false).unwrap_err().to_string();
        assert!(
            err.contains(".fileset.sqlite") && err.contains(".fileset.fjall"),
            "{err}"
        );
    }

    #[test]
    fn locate_errors_when_both_exist() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        std::fs::write(root.join(SQLITE_NAME), b"").unwrap();
        std::fs::create_dir(root.join(FJALL_NAME)).unwrap();
        let err = locate(&root, None, None, true).unwrap_err().to_string();
        assert!(err.contains("both"), "{err}");
    }

    #[test]
    fn locate_finds_a_redb_manifest_by_its_name_and_by_how_the_file_starts() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        let loc = locate(&root, None, Some(Backend::Redb), true).unwrap();
        assert_eq!((loc.backend, loc.exists), (Backend::Redb, false));
        assert_eq!(loc.path, root.join(REDB_NAME));
        open(&loc.path, Backend::Redb, OpenMode::Create)
            .unwrap()
            .close()
            .unwrap();
        let loc = locate(&root, None, None, false).unwrap();
        assert_eq!((loc.backend, loc.exists), (Backend::Redb, true));
        // Named by path, a file is SQLite unless it starts as a redb file does.
        let copy = root.join("copy-of-the-manifest");
        std::fs::copy(&loc.path, &copy).unwrap();
        let named = locate(&root, Some(&copy), None, false).unwrap();
        assert_eq!(named.backend, Backend::Redb);
        let err = locate(&root, Some(&copy), Some(Backend::Sqlite), true)
            .unwrap_err()
            .to_string();
        assert!(err.contains("already exists"), "{err}");
        // Beside another manifest, neither is chosen.
        std::fs::write(root.join(SQLITE_NAME), b"").unwrap();
        let err = locate(&root, None, None, true).unwrap_err().to_string();
        assert!(
            err.contains(SQLITE_NAME) && err.contains(REDB_NAME),
            "{err}"
        );
    }

    #[test]
    fn locate_rejects_store_flag_mismatch() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        std::fs::write(root.join(SQLITE_NAME), b"").unwrap();
        let err = locate(&root, None, Some(Backend::Fjall), true)
            .unwrap_err()
            .to_string();
        assert!(err.contains("already exists"), "{err}");
    }

    #[test]
    fn locate_manifest_dir_is_fjall() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        let m = root.join("m");
        std::fs::create_dir(&m).unwrap();
        let loc = locate(&root, Some(&m), None, false).unwrap();
        assert_eq!(loc.backend, Backend::Fjall);
        assert!(loc.exists);
    }

    #[test]
    fn locate_manifest_rejects_store_flag_mismatch() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        let m = root.join("m");
        std::fs::create_dir(&m).unwrap();
        let err = locate(&root, Some(&m), Some(Backend::Sqlite), true)
            .unwrap_err()
            .to_string();
        assert!(err.contains("already exists"), "{err}");
    }

    #[test]
    fn locate_manifest_missing_check_errors() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        let m = root.join("nope");
        let err = locate(&root, Some(&m), None, false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("no manifest at"), "{err}");
    }

    #[test]
    fn enclosing_manifest_finds_nearest_ancestor_only() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        let deeper = root.join("sub").join("deeper");
        std::fs::create_dir_all(&deeper).unwrap();
        assert_eq!(enclosing_manifest(&deeper), None);
        std::fs::create_dir(root.join(FJALL_NAME)).unwrap();
        assert_eq!(enclosing_manifest(&deeper), Some(root.join(FJALL_NAME)));
        assert_eq!(
            enclosing_manifest(&root.join("sub")),
            Some(root.join(FJALL_NAME))
        );
        // The directory's own manifest is not "enclosing".
        assert_eq!(enclosing_manifest(&root), None);
        // The nearest one wins.
        std::fs::write(root.join("sub").join(SQLITE_NAME), b"").unwrap();
        assert_eq!(
            enclosing_manifest(&deeper),
            Some(root.join("sub").join(SQLITE_NAME))
        );
    }

    #[test]
    fn locate_manifest_file_is_sqlite() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        let m = root.join("m");
        std::fs::write(&m, b"").unwrap();
        let loc = locate(&root, Some(&m), None, false).unwrap();
        assert_eq!(
            loc,
            Location {
                backend: Backend::Sqlite,
                path: m,
                exists: true
            }
        );
    }

    #[test]
    fn locate_manifest_through_a_symlink_reads_the_kind_behind_it() {
        use crate::platform::testutil::symlink;
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        if !crate::platform::testutil::symlinks_available(&root) {
            return;
        }
        std::fs::write(root.join("file"), b"").unwrap();
        std::fs::create_dir(root.join("dir")).unwrap();
        symlink(&root.join("file"), &root.join("to_file")).unwrap();
        symlink(&root.join("dir"), &root.join("to_dir")).unwrap();
        symlink(&root.join("gone"), &root.join("dangling")).unwrap();
        let backend = |name: &str| locate(&root, Some(&root.join(name)), None, true);
        assert_eq!(backend("to_file").unwrap().backend, Backend::Sqlite);
        assert_eq!(backend("to_dir").unwrap().backend, Backend::Fjall);
        // The link is there, so it is not "missing"; what it points at cannot be read.
        let err = backend("dangling").unwrap_err().to_string();
        assert!(err.starts_with("cannot stat manifest "), "{err}");
    }

    /// Unix only: a FIFO is the object that is neither, and Windows has none.
    #[cfg(unix)]
    #[test]
    fn locate_manifest_that_is_neither_file_nor_dir_errors() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        let m = root.join("p");
        assert!(std::process::Command::new("mkfifo")
            .arg(&m)
            .status()
            .unwrap()
            .success());
        let err = locate(&root, Some(&m), None, true).unwrap_err().to_string();
        assert!(err.contains("neither a file nor a directory"), "{err}");
    }

    #[test]
    fn locate_missing_manifest_for_update_takes_the_requested_backend() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        let m = root.join("new");
        let loc = locate(&root, Some(&m), None, true).unwrap();
        assert_eq!((loc.backend, loc.exists), (Backend::Sqlite, false));
        assert_eq!(loc.path, m);
        let loc = locate(&root, Some(&m), Some(Backend::Fjall), true).unwrap();
        assert_eq!((loc.backend, loc.exists), (Backend::Fjall, false));
        assert!(!m.exists(), "locate must not create anything");
    }

    #[test]
    fn store_path_inside_finds_a_manifest_below_the_root() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(&d);
        std::fs::create_dir(root.join("sub")).unwrap();
        let m = root.join("sub/m.sqlite");
        let loc = locate(&root, Some(&m), None, true).unwrap();
        assert_eq!(store_path_inside(&root, &loc), Some(m));
    }

    #[test]
    fn store_path_inside_does_not_take_a_sibling_name_prefix_for_the_root() {
        let d = tempfile::tempdir().unwrap();
        let base = canon(&d);
        let root = base.join("a");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(base.join("ab")).unwrap();
        let m = base.join("ab/m.sqlite");
        let loc = locate(&root, Some(&m), None, true).unwrap();
        assert_eq!(store_path_inside(&root, &loc), None);
    }

    #[test]
    fn store_path_inside_resolves_a_relative_manifest_against_the_cwd() {
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        let m = Path::new("relative-manifest.sqlite");
        let loc = locate(&cwd, Some(m), None, true).unwrap();
        assert_eq!(store_path_inside(&cwd, &loc), Some(cwd.join(m)));
        let d = tempfile::tempdir().unwrap();
        let elsewhere = canon(&d);
        assert_eq!(store_path_inside(&elsewhere, &loc), None);
    }

    #[test]
    fn store_path_inside_detects_outside() {
        let d = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let root = canon(&d);
        let loc = locate(&root, None, None, true).unwrap();
        assert_eq!(store_path_inside(&root, &loc), Some(root.join(SQLITE_NAME)));
        let m = canon(&other).join("x.sqlite");
        let loc = locate(&root, Some(&m), None, true).unwrap();
        assert_eq!(store_path_inside(&root, &loc), None);
    }
}
