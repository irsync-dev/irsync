//! Windows: no signals, permission bits, owners, xattrs or special files.
//! A child is asked to stop with Ctrl-Break, sent to the process group it
//! leads, and every child is in a job that ends with the harness.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::{FileExt, FileTypeExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_DIRECTORY, ERROR_FILENAME_EXCED_RANGE, ERROR_PATH_NOT_FOUND, HANDLE,
    STATUS_CONTROL_C_EXIT, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_WRITE_ATTRIBUTES,
};
use windows_sys::Win32::System::Console::{
    AllocConsole, GenerateConsoleCtrlEvent, GetConsoleProcessList, SetConsoleCtrlHandler,
    CTRL_BREAK_EVENT,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, WaitForMultipleObjects, WaitForSingleObject, CREATE_NEW_PROCESS_GROUP,
    PROCESS_SYNCHRONIZE,
};

/// Gives `cmd` its own profile folders, so irsync reads no config and
/// writes no state of whoever runs the harness: Windows programs find them
/// through `APPDATA` and `LOCALAPPDATA`, not `HOME` (which is set too, for
/// the programs that read it). `state` is the local one when given.
pub fn private_profile<'a>(
    cmd: &'a mut Command,
    home: &Path,
    state: Option<&Path>,
) -> &'a mut Command {
    let local = state.map_or_else(|| home.join("AppData").join("Local"), Path::to_path_buf);
    cmd.env("HOME", home)
        .env("APPDATA", home.join("AppData").join("Roaming"))
        .env("LOCALAPPDATA", local)
}

/// The size the system gives a symlink: always 0 here, as filegen and
/// fileset record it.
pub fn symlink_size(_target: &[u8]) -> u64 {
    0
}

/// `path` in the extended form (`\\?\C:\...`, `\\?\UNC\...`), where
/// Windows takes each name as it is: without it, a name that ends in a dot
/// or a space (which filegen makes on purpose) loses them, and names
/// another entry or none. A relative path is made absolute first; a path
/// already in that form, or one that cannot be made absolute, is kept.
pub fn exact(path: &Path) -> std::path::PathBuf {
    use std::path::{Component, Prefix};
    let Ok(abs) = std::path::absolute(path) else {
        return path.to_path_buf();
    };
    let mut out = std::ffi::OsString::new();
    let mut rest = abs.components();
    match rest.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(_) => {
                out.push(r"\\?\");
                out.push(p.as_os_str());
            }
            Prefix::UNC(server, share) => {
                out.push(r"\\?\UNC\");
                out.push(server);
                out.push(r"\");
                out.push(share);
            }
            _ => return abs,
        },
        _ => return abs,
    }
    let mut p = std::path::PathBuf::from(out);
    p.push(r"\");
    for c in rest {
        if let Component::Normal(n) = c {
            p.push(n);
        }
    }
    p
}

/// `path` made absolute, without the extended form (`\\?\`) that
/// `fs::canonicalize` gives: a batch file there will not start, and the
/// paths in `run.toml` read as the user typed them.
pub fn canonical(path: &Path) -> io::Result<std::path::PathBuf> {
    fs::metadata(path)?;
    std::path::absolute(path)
}

/// Sends Ctrl-Break to the process group `pid` leads, as pressing it in
/// their shared console does: every child starts in a group of its own
/// (`spawn_in_group`), so the event reaches that child and what it started,
/// and neither the harness nor its other children. `Err` of kind
/// `Unsupported` when the harness has no console (each child then got one
/// of its own): there is nothing to send the event through, and the
/// caller kills the child instead.
pub fn interrupt(pid: u32) -> io::Result<()> {
    if !has_console() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the harness has no console to send Ctrl-Break through",
        ));
    }
    // SAFETY: takes two integers and touches no memory of ours.
    if unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Ctrl-Break too: Windows has one way to ask a process to stop. filegen
/// takes any console event as "finish the step, save, exit".
pub fn terminate(pid: u32) -> io::Result<()> {
    interrupt(pid)
}

/// Whether `status` is that of a process that Ctrl-Break ended through
/// the system's default handler, before it had set up its own.
pub fn killed_by_terminate(status: &ExitStatus) -> bool {
    status.code() == Some(STATUS_CONTROL_C_EXIT)
}

/// The exit code of a filegen stopped by `terminate`: 128 plus SIGINT's
/// number, which filegen reports for every console event, and also the
/// code of one that a second event ended at once.
pub const FILEGEN_STOPPED: i32 = 130;

/// Calls `f` on each console event (Ctrl-C, Ctrl-Break, the console
/// closing), on a thread the system starts for that event, so a second
/// event is handled while the first still is. `f` is expected to exit the
/// process; if it returns, the event counts as handled. Set up once: later
/// calls keep the first `f`.
pub fn on_console_event(f: fn()) -> io::Result<()> {
    static HANDLER: OnceLock<fn()> = OnceLock::new();
    unsafe extern "system" fn routine(_event: u32) -> windows_sys::core::BOOL {
        if let Some(f) = HANDLER.get() {
            f();
        }
        1
    }
    if HANDLER.set(f).is_err() {
        return Ok(());
    }
    // SAFETY: `routine` is a plain function that lives as long as the
    // process, and Windows calls it on a thread of its own.
    if unsafe { SetConsoleCtrlHandler(Some(routine), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Whether the harness is attached to a console, which every child it
/// starts then shares.
pub fn has_console() -> bool {
    let mut one = 0u32;
    // SAFETY: the buffer holds one u32, which is the count passed; with
    // more processes attached the call writes nothing and returns the
    // count, which is still not 0.
    unsafe { GetConsoleProcessList(&mut one, 1) != 0 }
}

/// Gives this process a console if it has none, so the children it starts
/// after this share it and Ctrl-Break can reach them. For tests: a CI
/// runner starts them with no console, where every Ctrl-Break test would
/// otherwise skip. The console of a process that had none has no window
/// anyone sees on a CI runner; on a desktop it opens one.
pub fn ensure_console() -> io::Result<()> {
    if has_console() {
        return Ok(());
    }
    // SAFETY: takes nothing and touches no memory of ours.
    if unsafe { AllocConsole() } == 0 {
        let e = io::Error::last_os_error();
        // Another thread made one meanwhile (tests run side by side in one
        // process): the call fails because there is one.
        if !has_console() {
            return Err(e);
        }
    }
    Ok(())
}

/// Whether the process `pid` is still running.
pub fn running(pid: u32) -> bool {
    // SAFETY: takes integers and returns a new handle, or null.
    let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if h.is_null() {
        return false;
    }
    // SAFETY: `h` is the process handle opened above.
    let still = unsafe { WaitForSingleObject(h, 0) } == WAIT_TIMEOUT;
    // SAFETY: `h` was opened above and is closed once.
    unsafe { CloseHandle(h) };
    still
}

/// A job object whose processes all end when it closes: when the harness
/// exits, however it exits, since the system closes its handles then.
pub struct Job(HANDLE);

// SAFETY: a job handle is a kernel object reference; any thread may use or
// close it.
unsafe impl Send for Job {}
// SAFETY: as above; the calls made through `&Job` do not change the handle.
unsafe impl Sync for Job {}

impl Job {
    pub fn new() -> io::Result<Job> {
        // SAFETY: no security attributes and no name: both may be null.
        let h = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Job(h);
        // SAFETY: the structure is plain data, valid when all zero.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` is the structure this class takes, and the length
        // passed is its size; the call only reads it.
        let ok = unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of_val(&info) as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    /// Puts `child` in the job.
    pub fn adopt(&self, child: &Child) -> io::Result<()> {
        // SAFETY: both handles are open: the job's until `self` drops, the
        // child's until `child` drops.
        if unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and closed only here.
        unsafe { CloseHandle(self.0) };
    }
}

/// Spawns `cmd` as the leader of a process group of its own, so that
/// `interrupt` can reach it alone (Windows turns Ctrl-C off in such a
/// group; Ctrl-Break still arrives), and puts it in the harness's job, so
/// it does not outlive the harness. A child that cannot join the job is
/// killed, and the error returned.
pub fn spawn_in_group(cmd: &mut Command) -> io::Result<Child> {
    static JOB: OnceLock<io::Result<Job>> = OnceLock::new();
    let job = match JOB.get_or_init(Job::new) {
        Ok(job) => job,
        Err(e) => return Err(io::Error::new(e.kind(), format!("creating a job: {e}"))),
    };
    let mut child = cmd.creation_flags(CREATE_NEW_PROCESS_GROUP).spawn()?;
    if let Err(e) = job.adopt(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::new(
            e.kind(),
            format!("putting the child in a job: {e}"),
        ));
    }
    Ok(child)
}

/// Waits up to `limit` for every process in `pids` to exit; a pid that
/// no longer exists counts as exited. Used by the console event handler,
/// which holds no `Child` of its own.
pub fn wait_for_exit(pids: &[u32], limit: Duration) {
    let handles: Vec<HANDLE> = pids
        .iter()
        // SAFETY: takes integers and returns a new handle, or null.
        .map(|&pid| unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) })
        .filter(|h| !h.is_null())
        .collect();
    if !handles.is_empty() {
        let ms = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: `handles` holds `handles.len()` open process handles
        // (far fewer than the limit of 64).
        unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 1, ms) };
    }
    for h in handles {
        // SAFETY: each handle was opened above and is closed once.
        unsafe { CloseHandle(h) };
    }
}

/// Files get the access of their folder; irsync checks no mode here.
pub fn owner_only(o: &mut OpenOptions) -> &mut OpenOptions {
    o
}

/// Whether `m` is a file the system could run. Windows goes by the name,
/// which the caller gives with its `.exe`.
pub fn is_executable(m: &fs::Metadata) -> bool {
    m.is_file()
}

/// Whether `e` says a path's parent is not a directory: Windows says the
/// path was not found, or that a name is not a directory.
pub fn is_not_a_dir(e: &io::Error) -> bool {
    e.raw_os_error()
        .is_some_and(|c| c == ERROR_PATH_NOT_FOUND as i32 || c == ERROR_DIRECTORY as i32)
}

/// Whether `e` says a name or path is too long.
pub fn is_name_too_long(e: &io::Error) -> bool {
    e.raw_os_error() == Some(ERROR_FILENAME_EXCED_RANGE as i32)
}

/// Reads exactly `buf.len()` bytes of `f` at `offset`. `seek_read` moves
/// the cursor, which no caller uses.
pub fn read_exact_at(f: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !buf.is_empty() {
        match f.seek_read(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// There are no uids or gids: the harness never runs as root here.
pub fn owner(_path: &Path) -> io::Result<(u32, u32)> {
    Ok((0, 0))
}

/// There are no permission bits; 0, as filegen and fileset record.
pub fn mode(_m: &fs::Metadata) -> u32 {
    0
}

/// There are no permission bits to set.
pub fn set_mode(_path: &Path, _mode: u32) -> Result<()> {
    Ok(())
}

/// A new directory is writable already.
pub fn make_dir_writable(_path: &Path) -> Result<()> {
    Ok(())
}

/// Sets `to`'s access and modification times to `m`'s (in steps of
/// 100 ns), on the entry itself, a symlink or a directory too.
pub fn copy_times(to: &Path, m: &fs::Metadata) -> Result<()> {
    let times = fs::FileTimes::new()
        .set_accessed(
            m.accessed()
                .with_context(|| format!("atime of {}", to.display()))?,
        )
        .set_modified(
            m.modified()
                .with_context(|| format!("mtime of {}", to.display()))?,
        );
    OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(to)
        .and_then(|f| f.set_times(times))
        .with_context(|| format!("setting times of {}", to.display()))
}

/// There are no owners to copy.
pub fn copy_owner(_to: &Path, _m: &fs::Metadata) -> Result<()> {
    Ok(())
}

/// There are no extended attributes to copy (irsync carries none).
pub fn copy_xattrs(_from: &Path, _to: &Path) -> Result<()> {
    Ok(())
}

/// Makes `to` a symlink with `from`'s target and kind (file or directory
/// link). Needs the right to make symlinks.
pub fn copy_symlink(from: &Path, to: &Path, m: &fs::Metadata) -> Result<()> {
    let target = fs::read_link(from).with_context(|| format!("readlink {}", from.display()))?;
    if m.file_type().is_symlink_dir() {
        std::os::windows::fs::symlink_dir(&target, to)
    } else {
        std::os::windows::fs::symlink_file(&target, to)
    }
    .with_context(|| format!("symlink {}", to.display()))
}

/// A junction or another reparse point that is not a symlink: irsync skips
/// these, and the harness does not copy them.
pub fn copy_special(from: &Path, _to: &Path, _m: &fs::Metadata) -> Result<()> {
    bail!(
        "cannot copy {}: a reparse point that is not a symlink",
        from.display()
    )
}

/// A named pipe for tests: a program that reads it as a file waits until
/// this is dropped, and then finds it empty.
#[cfg(test)]
pub struct HeldPipe {
    path: String,
    handle: HANDLE,
}

#[cfg(test)]
impl HeldPipe {
    /// A pipe named after `name` and this process.
    pub fn new(name: &str) -> io::Result<Self> {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_OUTBOUND;
        use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_NOWAIT, PIPE_TYPE_BYTE};

        let path = format!(r"\\.\pipe\irsync-stress-{name}-{}", std::process::id());
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` ends in a NUL and outlives the call, and a null
        // security descriptor asks for the default one.
        let handle = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_OUTBOUND,
                PIPE_TYPE_BYTE | PIPE_NOWAIT,
                1,
                0,
                0,
                0,
                std::ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { path, handle })
    }

    /// The path a program opens it by.
    pub fn path(&self) -> &Path {
        Path::new(&self.path)
    }

    /// Whether a program has opened it.
    pub fn opened(&self) -> bool {
        use windows_sys::Win32::Foundation::ERROR_PIPE_CONNECTED;
        use windows_sys::Win32::System::Pipes::ConnectNamedPipe;

        // SAFETY: `handle` is the pipe made in `new`, open until the drop.
        // With PIPE_NOWAIT the call returns at once, so it needs no
        // OVERLAPPED.
        let made = unsafe { ConnectNamedPipe(self.handle, std::ptr::null_mut()) };
        // With PIPE_NOWAIT success only means that the pipe now listens.
        made == 0 && io::Error::last_os_error().raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32)
    }
}

#[cfg(test)]
impl Drop for HeldPipe {
    fn drop(&mut self) {
        // SAFETY: `handle` was opened in `new` and is closed once.
        unsafe { CloseHandle(self.handle) };
    }
}
