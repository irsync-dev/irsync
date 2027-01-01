//! Runs a test with a temporary folder of its own and notes the test's name
//! beside it, so `tools/ci.sh check` can say which test left files behind
//! (#1341). nextest starts every test through it, as its target runner:
//! `own_temp_dir TEST_BINARY ARGS...`.
//!
//! An example and not a program of the crate: the tests' build makes it, but
//! nothing installs it.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(program) = args.next() else {
        fail("usage: own_temp_dir PROGRAM [ARGS...]");
    };
    let mut command = Command::new(&program);
    command.args(args);
    // nextest also lists the tests of a binary through its runner; then there
    // is no test to name.
    if let Some(test) = std::env::var_os("NEXTEST_TEST_NAME") {
        let binary = std::env::var_os("NEXTEST_BINARY_ID").unwrap_or_default();
        match own_folder(&std::env::temp_dir(), &binary, &test) {
            Ok(dir) => {
                for name in ["TMPDIR", "TEMP", "TMP"] {
                    command.env(name, &dir);
                }
            }
            Err(e) => fail(&format!("cannot make a temporary folder: {e}")),
        }
    }
    let e = run(command);
    fail(&format!("cannot run {}: {e}", program.display()));
}

fn fail(message: &str) -> ! {
    eprintln!("own_temp_dir: {message}");
    std::process::exit(1);
}

/// A new folder `N` in `base`, with the test's name in `N.test` beside it. N
/// starts at the process id: short, as a Unix socket's path may not be long,
/// and rarely taken, as only an id used twice in one run finds it there.
fn own_folder(base: &Path, binary: &OsString, test: &OsString) -> io::Result<PathBuf> {
    let mut n = std::process::id();
    let dir = loop {
        let dir = base.join(n.to_string());
        match make_private(&dir) {
            Ok(()) => break dir,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n = n.wrapping_add(1),
            Err(e) => return Err(e),
        }
    };
    let name = format!("{} {}\n", binary.display(), test.display());
    std::fs::write(dir.with_extension("test"), name)?;
    Ok(dir)
}

#[cfg(unix)]
fn make_private(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(dir)
}

#[cfg(not(unix))]
fn make_private(dir: &Path) -> io::Result<()> {
    std::fs::create_dir(dir)
}

/// Becomes the test, so nextest's signals and the test's way to end stay as
/// they are without a runner. Returns only when that fails.
#[cfg(unix)]
fn run(mut command: Command) -> io::Error {
    use std::os::unix::process::CommandExt;
    command.exec()
}

/// Windows cannot replace a process, so this one waits and passes on the exit
/// code. nextest stops a hung test with its whole job object, the test too.
#[cfg(not(unix))]
fn run(mut command: Command) -> io::Error {
    match command.status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(e) => e,
    }
}
