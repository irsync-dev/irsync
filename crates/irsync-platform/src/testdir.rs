//! Temporary folders for tests that outlive what the test started.
//!
//! Windows does not remove a file another handle holds open the way SQLite
//! opens its database, and `tempfile` says nothing when it cannot remove a
//! folder. So a folder dropped before the index in it is closed stays
//! behind, 50 KB and more a test (#1288). For a daemon that is a process of
//! its own, declare the folder after it in the struct: fields drop in that
//! order. In an async test that is not enough: a daemon, a session or a
//! writer has tasks that use the index until the test's runtime ends, after
//! everything in the test's body is dropped. Give the folder of an index
//! there to [`until_test_ends`].

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

thread_local! {
    /// Removed when the thread ends. A test's runtime is made and dropped on
    /// the test's own thread, so by then its tasks are gone.
    static KEPT: RefCell<Vec<TempDir>> = const { RefCell::new(Vec::new()) };
}

/// The path of a folder [`until_test_ends`] keeps.
#[derive(Clone, Debug)]
pub struct TestDir(PathBuf);

impl TestDir {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// Keeps `dir` until the calling thread, the test's, ends, and removes it
/// then.
pub fn until_test_ends(dir: TempDir) -> TestDir {
    let path = dir.path().to_path_buf();
    KEPT.with_borrow_mut(|kept| kept.push(dir));
    TestDir(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_folder_goes_when_its_thread_ends() {
        let path = std::thread::spawn(|| {
            let dir = until_test_ends(tempfile::tempdir().unwrap());
            let path = dir.path().to_path_buf();
            drop(dir);
            assert!(path.is_dir(), "removed before the thread ended");
            path
        })
        .join()
        .unwrap();
        assert!(!path.exists(), "still there after the thread ended");
    }
}
