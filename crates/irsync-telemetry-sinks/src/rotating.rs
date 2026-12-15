//! The daemon's own log file, kept small: when a line would take it past
//! [`LIMIT`], the file is moved aside to `NAME.1` (replacing the one
//! there) and a new one is started. At most about twice the limit stays.
//! Used wherever no service manager keeps the log (launchd, a daemon in the
//! background, FreeBSD); a systemd service logs to the journal instead.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tracing_subscriber::fmt::MakeWriter;

/// How large the log grows before it is moved aside: 10 MiB.
pub const LIMIT: u64 = 10 * 1024 * 1024;

/// A log file that moves itself aside at a size limit. Each write is one
/// log line (the fmt layer writes a whole event at once), so a line is
/// never split between the two files.
pub struct RotatingFile {
    state: Mutex<State>,
}

struct State {
    path: PathBuf,
    file: File,
    len: u64,
    limit: u64,
}

impl RotatingFile {
    /// Opens `path` to append to, for the owner only, rotating at [`LIMIT`].
    pub fn open(path: &Path) -> io::Result<RotatingFile> {
        RotatingFile::with_limit(path, LIMIT)
    }

    /// As [`RotatingFile::open`], rotating at `limit` bytes.
    pub fn with_limit(path: &Path, limit: u64) -> io::Result<RotatingFile> {
        let file = irsync_engine::platform::daemonize::open_log(path)?;
        let len = file.metadata()?.len();
        Ok(RotatingFile {
            state: Mutex::new(State {
                path: path.to_path_buf(),
                file,
                len,
                limit,
            }),
        })
    }

    /// Where the old lines go: `path` with `.1` added.
    pub fn old_path(path: &Path) -> PathBuf {
        let mut s = path.as_os_str().to_owned();
        s.push(".1");
        PathBuf::from(s)
    }
}

impl State {
    /// Moves the file aside to [`RotatingFile::old_path`] and starts a new one.
    fn rotate(&mut self) -> io::Result<()> {
        std::fs::rename(&self.path, RotatingFile::old_path(&self.path))?;
        self.file = irsync_engine::platform::daemonize::open_log(&self.path)?;
        self.len = 0;
        Ok(())
    }
}

impl Write for &RotatingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.len > 0 && s.len + buf.len() as u64 > s.limit {
            // A log that cannot be moved aside keeps growing rather than
            // losing lines.
            let _ = s.rotate();
        }
        let n = s.file.write(buf)?;
        s.len += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.file.flush()
    }
}

impl<'a> MakeWriter<'a> for RotatingFile {
    type Writer = &'a RotatingFile;

    fn make_writer(&'a self) -> Self::Writer {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap_or_default()
    }

    #[test]
    fn writes_lines_to_the_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("daemon.log");
        let f = RotatingFile::with_limit(&p, 100).unwrap();
        (&f).write_all(b"one\n").unwrap();
        (&f).write_all(b"two\n").unwrap();
        assert_eq!(read(&p), "one\ntwo\n");
        assert!(!RotatingFile::old_path(&p).exists());
    }

    #[test]
    fn moves_the_file_aside_at_the_limit_and_keeps_one_old_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("daemon.log");
        let old = RotatingFile::old_path(&p);
        assert_eq!(old, d.path().join("daemon.log.1"));
        let f = RotatingFile::with_limit(&p, 100).unwrap();
        let line = |c: char| format!("{}\n", c.to_string().repeat(59));
        (&f).write_all(line('a').as_bytes()).unwrap();
        (&f).write_all(line('b').as_bytes()).unwrap();
        assert_eq!(read(&old), line('a'));
        assert_eq!(read(&p), line('b'));
        (&f).write_all(line('c').as_bytes()).unwrap();
        assert_eq!(read(&old), line('b'));
        assert_eq!(read(&p), line('c'));
    }

    #[test]
    fn a_line_longer_than_the_limit_is_written_whole() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("daemon.log");
        let f = RotatingFile::with_limit(&p, 10).unwrap();
        let long = "x".repeat(30) + "\n";
        (&f).write_all(long.as_bytes()).unwrap();
        assert_eq!(read(&p), long);
        assert!(!RotatingFile::old_path(&p).exists());
    }

    #[test]
    fn counts_what_an_earlier_run_left_in_the_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("daemon.log");
        std::fs::write(&p, "e".repeat(80)).unwrap();
        let f = RotatingFile::with_limit(&p, 100).unwrap();
        (&f).write_all(&[b'n'; 30]).unwrap();
        assert_eq!(read(&RotatingFile::old_path(&p)), "e".repeat(80));
        assert_eq!(read(&p), "n".repeat(30));
    }
}
