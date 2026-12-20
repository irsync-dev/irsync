//! The prompt of `irsync remote SERVER` (ADR-0060): the `remote` commands
//! typed one after another, each applied at once, and `begin` ... `commit`
//! to send a group of changes as one transaction. Also its way to the
//! server, and its Ctrl-C.

use std::future::Future;
use std::io::{self, Write};
use std::pin::Pin;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::bail;
use clap::{FromArgMatches, Subcommand};
use esh::{EndAction, OutputKind, PromptEnd, Shell, ShellConfig, ShellError};
use irsync_client::admin::{run_remote, Nacked, RemoteOutcome, RemoteRequest};
use irsync_client::Connected;
use irsync_engine::fs::paths::escape_text;
use tokio_util::sync::CancellationToken;

use super::group::{changes_text, nack_text, rebuilt, Group};
use super::{plan, print, Interrupted, Plan, Shape};
use crate::cli::RemoteCmd;

/// One connection to the server that answers requests. A trait so tests
/// can stand in for the server.
pub trait Remote: Send + Sync {
    fn ask(
        &self,
        req: RemoteRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<RemoteOutcome>> + Send + '_>>;
}

impl Remote for Connected {
    fn ask(
        &self,
        req: RemoteRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<RemoteOutcome>> + Send + '_>> {
        Box::pin(run_remote(self, req))
    }
}

/// Ctrl-C for the command that is running: it reaches that command only.
#[derive(Clone, Default)]
pub struct Cancel(Arc<Mutex<Slot>>);

/// The running command's token, and whether the run is stopping.
#[derive(Default)]
struct Slot {
    running: Option<CancellationToken>,
    stopping: bool,
}

impl Cancel {
    /// The slot is always whole, so a panic elsewhere can't have broken it.
    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A fresh token for the command now running; one cancelled already
    /// once the run is stopping, so that command sends nothing.
    pub fn start(&self) -> CancellationToken {
        let t = CancellationToken::new();
        let mut s = self.slot();
        if s.stopping {
            t.cancel();
        }
        s.running = Some(t.clone());
        t
    }

    /// The command is over.
    pub fn done(&self) {
        self.slot().running = None;
    }

    /// Cancels the running command; false when none runs.
    pub fn cancel(&self) -> bool {
        match self.slot().running.as_ref() {
            Some(t) => {
                t.cancel();
                true
            }
            None => false,
        }
    }

    /// Ctrl-C of piped input: cancels the running command, and every
    /// command started after it. True when a command was running, which
    /// then ends the run itself; false when the caller must.
    pub fn stop(&self) -> bool {
        let mut s = self.slot();
        s.stopping = true;
        match s.running.as_ref() {
            Some(t) => {
                t.cancel();
                true
            }
            None => false,
        }
    }
}

/// How a request to the server ended.
enum Dialled {
    Answer(anyhow::Result<RemoteOutcome>),
    /// Ctrl-C came before it was sent: nothing went out.
    NotSent,
    /// Ctrl-C came while it was out: the server may have it.
    CutOff,
}

/// What the prompt runs: the `remote` commands and those of a group.
#[derive(Subcommand)]
enum ShellCmd {
    #[command(flatten)]
    Remote(RemoteCmd),
    /// Start a group of changes, sent as one transaction at `commit`.
    Begin,
    /// Send the group's changes to the server: all of them apply, or none.
    Commit,
    /// Drop the group's changes without sending them.
    Discard,
    /// List the group's changes, numbered from 1.
    Pending,
}

/// What the shell is built from. The caller owns the runtime, the way to
/// the server and Ctrl-C, so the TUI console can give its own.
pub struct Parts {
    /// The server's name as typed.
    pub server: String,
    /// `-q`: leave out the status lines.
    pub quiet: bool,
    /// A person is typing; false for piped input.
    pub interactive: bool,
    pub handle: tokio::runtime::Handle,
    pub remote: Arc<dyn Remote>,
    pub cancel: Cancel,
}

/// What the prompt holds between lines, and what the caller reads after it.
#[derive(Default)]
pub struct Session {
    /// The open group, if any.
    pub group: Option<Group>,
    /// The user was warned that leaving drops the group.
    pub warned: bool,
    /// The changes in a group still open when piped input ended, even
    /// none: the run failed.
    pub unfinished: Option<usize>,
    /// Ctrl-C stopped a command of piped input.
    pub interrupted: bool,
    /// What Ctrl-C cut off after it was sent, so whether the server
    /// applied it is not known.
    pub cut_off: Option<CutOff>,
    /// The line saying the run was interrupted has been printed: by the
    /// Ctrl-C listener or after the prompt, never both.
    pub told: bool,
}

/// What a piped Ctrl-C cut off after it had gone to the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutOff {
    /// A `commit` of the group.
    Commit,
    /// One change sent at once, outside a group.
    Change,
}

impl Session {
    /// The changes queued in the open group; 0 with none open.
    pub fn queued(&self) -> usize {
        self.group.as_ref().map_or(0, Group::len)
    }

    /// What piped input to `server` says when Ctrl-C ends it.
    pub fn interrupted_text(&self, server: &str) -> String {
        let n = changes_text(self.queued());
        let server = escape_text(server);
        match self.cut_off {
            Some(CutOff::Commit) => format!(
                "irsync remote: interrupted with {n} queued; not known whether {server} applied them"
            ),
            Some(CutOff::Change) => format!(
                "irsync remote: interrupted; not known whether {server} applied the change"
            ),
            None => format!("irsync remote: interrupted with {n} not committed"),
        }
    }

    /// [`interrupted_text`](Self::interrupted_text) the first time, then
    /// `None`: the Ctrl-C listener and the end of the prompt may both get
    /// there, and only one may say it.
    pub fn tell_interrupted(&mut self, server: &str) -> Option<String> {
        if std::mem::replace(&mut self.told, true) {
            return None;
        }
        Some(self.interrupted_text(server))
    }
}

/// Builds the prompt for `parts.server`, and the session it keeps. Call it
/// on the thread that runs the prompt, never on one of the runtime's
/// workers: each command waits on the runtime.
pub fn build(parts: Parts) -> (Arc<dyn Shell>, Arc<Mutex<Session>>) {
    let session = Arc::new(Mutex::new(Session::default()));
    let ctx = Arc::new(Ctx {
        parts,
        session: session.clone(),
    });
    let (on_line, on_prompt, on_end, on_failed) = (ctx.clone(), ctx.clone(), ctx.clone(), ctx);
    let shell = ShellConfig::new(
        "irsync",
        env!("CARGO_PKG_NAME"),
        irsync_engine::build_info::LONG_VERSION.as_str(),
    )
    .no_init_tracing()
    .shell_cmds(Arc::new(ShellCmd::augment_subcommands))
    .shell_handler(Arc::new(move |sh, m| match ShellCmd::from_arg_matches(m) {
        Ok(cmd) => on_line.run(sh, cmd),
        // esh's own commands (`exit`, `alias`, ...).
        Err(_) => Err(ShellError::CommandNotFound),
    }))
    .prompt_text(Arc::new(move |_| on_prompt.prompt()))
    .on_prompt_end(Arc::new(move |sh, end| on_end.end(sh, end)))
    .on_line_failed(Arc::new(move |_, _| on_failed.line_failed()))
    .build();
    (shell, session)
}

/// Writes `line` and a newline to the shell's output of `kind`.
fn say(sh: &dyn Shell, kind: OutputKind, line: &str) -> Result<(), ShellError> {
    sh.write_output(kind, format!("{line}\n").as_bytes())
}

/// The shell's output of one kind, as a writer for the printers.
struct Sink<'a>(&'a dyn Shell, OutputKind);

impl Write for Sink<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write_output(self.1, buf).map_err(io::Error::other)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A printer's exit code as the prompt's.
fn exit_code(code: i32) -> ExitCode {
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

/// What the handler and the hooks share.
struct Ctx {
    parts: Parts,
    session: Arc<Mutex<Session>>,
}

impl Ctx {
    /// The session is always whole between steps, so a panic elsewhere
    /// can't have broken it.
    fn session(&self) -> MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The server's name, escaped for the terminal.
    fn server(&self) -> String {
        escape_text(&self.parts.server)
    }

    /// Runs one command. Its errors are printed here and give exit code 1,
    /// so the prompt goes on; only Ctrl-C in piped input ends it.
    fn run(&self, sh: &dyn Shell, cmd: ShellCmd) -> esh::HandlerResult {
        let done = match cmd {
            ShellCmd::Remote(c) => self.remote(sh, &c),
            ShellCmd::Begin => self.begin(),
            ShellCmd::Commit => self.commit(sh),
            ShellCmd::Discard => self.discard(sh),
            ShellCmd::Pending => self.pending(sh),
        };
        match done {
            Ok(code) => Ok(code),
            Err(e) if e.is::<Interrupted>() => Err(ShellError::Fatal("interrupted".into())),
            Err(e) => {
                let text = escape_text(&format!("{e:#}"));
                say(sh, OutputKind::Error, &format!("irsync remote: {text}"))?;
                Ok(ExitCode::from(1))
            }
        }
    }

    /// `SERVER> `, or `SERVER (begin, N)> ` while a group is open.
    fn prompt(&self) -> String {
        let server = self.server();
        match &self.session().group {
            Some(g) => format!("{server} (begin, {})> ", g.len()),
            None => format!("{server}> "),
        }
    }

    /// `exit` or end of input. At a terminal, a group with changes in it
    /// earns one warning, and the prompt goes on; piped input that ends with
    /// a group open is an error the caller reports through `unfinished`.
    fn end(&self, sh: &dyn Shell, end: PromptEnd) -> EndAction {
        let mut s = self.session();
        let Some(n) = s.group.as_ref().map(Group::len) else {
            return EndAction::End;
        };
        if !self.parts.interactive {
            s.unfinished = Some(n);
            drop(s);
            let text = format!(
                "irsync remote: input ended with {} not committed",
                changes_text(n)
            );
            // Nowhere left to say it; the exit code still tells.
            let _ = say(sh, OutputKind::Error, &text);
            return EndAction::End;
        }
        if n == 0 || !end.can_continue || s.warned {
            return EndAction::End;
        }
        s.warned = true;
        drop(s);
        let text = format!(
            "{} not committed; type exit again to drop them",
            changes_text(n)
        );
        // A warning that can't be shown must not keep the user here.
        match say(sh, OutputKind::Error, &text) {
            Ok(()) => EndAction::Continue,
            Err(_) => EndAction::End,
        }
    }

    /// A line of piped input failed: a group open now must not commit.
    fn line_failed(&self) {
        if self.parts.interactive {
            return;
        }
        if let Some(g) = self.session().group.as_mut() {
            g.mark_failed();
        }
    }

    /// Sends `req` and waits for the answer, unless Ctrl-C stops it.
    fn dial(&self, req: RemoteRequest) -> Dialled {
        let token = self.parts.cancel.start();
        if token.is_cancelled() {
            self.parts.cancel.done();
            return Dialled::NotSent;
        }
        let answer = self.parts.handle.block_on(async {
            tokio::select! {
                r = self.parts.remote.ask(req) => Dialled::Answer(r),
                () = token.cancelled() => Dialled::CutOff,
            }
        });
        self.parts.cancel.done();
        answer
    }

    /// Ctrl-C stopped a command. At a terminal it says `text` and the
    /// prompt goes on (exit code 130 for the line); piped input ends.
    fn interrupted(&self, sh: &dyn Shell, text: &str) -> anyhow::Result<ExitCode> {
        if self.parts.interactive {
            say(sh, OutputKind::Error, text)?;
            return Ok(ExitCode::from(130));
        }
        self.session().interrupted = true;
        Err(Interrupted.into())
    }

    /// Prints `outcome` as `irsync remote` does.
    fn print(
        &self,
        sh: &dyn Shell,
        shape: &Shape,
        outcome: RemoteOutcome,
    ) -> anyhow::Result<ExitCode> {
        let code = print(
            shape,
            &self.parts.server,
            outcome,
            self.parts.quiet,
            &mut Sink(sh, OutputKind::Normal),
            &mut Sink(sh, OutputKind::Error),
        )?;
        Ok(exit_code(code))
    }

    /// A status line, which `-q` leaves out.
    fn status(&self, sh: &dyn Shell, line: &str) -> Result<(), ShellError> {
        if self.parts.quiet {
            return Ok(());
        }
        say(sh, OutputKind::Error, line)
    }

    /// A `remote` command: a change is queued while a group is open and
    /// sent at once otherwise; a read or `index` is sent at once.
    fn remote(&self, sh: &dyn Shell, cmd: &RemoteCmd) -> anyhow::Result<ExitCode> {
        let server = &self.parts.server;
        let Plan { request, shape } = plan(server, cmd, None)?;
        let is_read = matches!(request, RemoteRequest::View | RemoteRequest::Config(_));
        if let RemoteRequest::Change(changes) = request {
            let mut s = self.session();
            let Some(group) = s.group.as_mut() else {
                drop(s);
                return self.send(sh, RemoteRequest::Change(changes), &shape);
            };
            let mut n = group.len();
            for change in changes {
                let shown = sh
                    .current_line()
                    .map(|l| l.trim().to_string())
                    .unwrap_or_else(|| rebuilt(&change));
                n = group.push(server, change, shown)?;
            }
            // Another change: leaving drops more than the warning said.
            s.warned = false;
            drop(s);
            self.status(sh, &format!("queued ({n})"))?;
            return Ok(ExitCode::SUCCESS);
        }
        let code = self.send(sh, request, &shape)?;
        let queued = self.session().queued();
        if is_read && queued > 0 {
            let note = format!(
                "note: {} queued, not on {} yet",
                changes_text(queued),
                self.server()
            );
            say(sh, OutputKind::Error, &note)?;
        }
        Ok(code)
    }

    /// Sends `req` at once and prints the answer.
    fn send(&self, sh: &dyn Shell, req: RemoteRequest, shape: &Shape) -> anyhow::Result<ExitCode> {
        let is_change = matches!(req, RemoteRequest::Change(_));
        match self.dial(req) {
            Dialled::Answer(answer) => self.print(sh, shape, answer?),
            _ if matches!(shape, Shape::Indexed) => {
                let s = self.server();
                let text = format!("irsync: indexing goes on on {s}; see irsync remote {s} index");
                self.interrupted(sh, &text)
            }
            Dialled::CutOff if is_change => {
                if !self.parts.interactive {
                    // The caller says it, once.
                    self.session().cut_off = Some(CutOff::Change);
                }
                let text = format!(
                    "irsync remote: interrupted; not known whether {} applied the change",
                    self.server()
                );
                self.interrupted(sh, &text)
            }
            _ => self.interrupted(sh, "interrupted"),
        }
    }

    fn begin(&self) -> anyhow::Result<ExitCode> {
        let mut s = self.session();
        if s.group.is_some() {
            bail!("a group is already open; commit or discard it first");
        }
        s.group = Some(Group::new());
        s.warned = false;
        Ok(ExitCode::SUCCESS)
    }

    /// Sends the group as one transaction. The group closes only when the
    /// server applied it; on a refusal, no answer or Ctrl-C it stays open.
    fn commit(&self, sh: &dyn Shell) -> anyhow::Result<ExitCode> {
        let changes = {
            let s = self.session();
            let Some(group) = &s.group else {
                bail!("no group is open: changes apply at once");
            };
            if group.failed() {
                bail!("a line in this group failed; discard it and start again");
            }
            group.changes()
        };
        if changes.is_empty() {
            self.close();
            return Ok(ExitCode::SUCCESS);
        }
        let unknown = |e: &str| {
            format!(
                "irsync remote: {}; not known whether {} applied the group, which is still open",
                escape_text(e),
                self.server()
            )
        };
        let text = match self.dial(RemoteRequest::Change(changes)) {
            Dialled::Answer(Ok(outcome)) => {
                self.close();
                return self.print(sh, &Shape::Applied, outcome);
            }
            Dialled::Answer(Err(e)) => match e.downcast_ref::<Nacked>() {
                Some(n) => match &self.session().group {
                    Some(g) => nack_text(n, g),
                    None => format!("irsync remote: {}", escape_text(&n.reason)),
                },
                None => unknown(&format!("{e:#}")),
            },
            _ if self.parts.interactive => unknown("interrupted"),
            // Stopped before it went out: nothing was sent.
            Dialled::NotSent => return self.interrupted(sh, "interrupted"),
            Dialled::CutOff => {
                // The caller says it, once, with the count.
                self.session().cut_off = Some(CutOff::Commit);
                return self.interrupted(sh, "interrupted");
            }
        };
        say(sh, OutputKind::Error, &text)?;
        Ok(ExitCode::from(1))
    }

    fn close(&self) {
        let mut s = self.session();
        s.group = None;
        s.warned = false;
    }

    fn discard(&self, sh: &dyn Shell) -> anyhow::Result<ExitCode> {
        let Some(group) = self.session().group.take() else {
            bail!("no group is open");
        };
        self.close();
        self.status(sh, &format!("dropped {}", changes_text(group.len())))?;
        Ok(ExitCode::SUCCESS)
    }

    fn pending(&self, sh: &dyn Shell) -> anyhow::Result<ExitCode> {
        let text = match &self.session().group {
            None => "no group is open\n".to_string(),
            Some(g) if g.is_empty() => "no changes queued\n".to_string(),
            Some(g) => g
                .items()
                .iter()
                .enumerate()
                .map(|(i, q)| format!("{}  {}\n", i + 1, escape_text(&q.shown)))
                .collect(),
        };
        sh.write_output(OutputKind::Normal, text.as_bytes())?;
        Ok(ExitCode::SUCCESS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use esh::{LineSource, PromptOutput};
    use irsync_proto::v1::Change;
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

    #[test]
    fn cancel_reaches_only_the_running_command() {
        let c = Cancel::default();
        assert!(!c.cancel());
        let t = c.start();
        assert!(c.cancel());
        assert!(t.is_cancelled());
        c.done();
        assert!(!c.cancel());
        assert!(!c.start().is_cancelled());
    }

    #[test]
    fn a_command_started_after_stop_is_cancelled_at_once() {
        let c = Cancel::default();
        assert!(!c.stop());
        assert!(c.start().is_cancelled());
        c.done();
        let c = Cancel::default();
        let t = c.start();
        assert!(c.stop());
        assert!(t.is_cancelled());
        c.done();
        assert!(c.start().is_cancelled());
    }

    #[test]
    fn piped_input_stopped_between_commands_sends_nothing() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let fake = Arc::new(Fake::default());
        let cancel = Cancel::default();
        assert!(!cancel.stop());
        let (shell, session) = build(Parts {
            server: "s".into(),
            quiet: false,
            interactive: false,
            handle: rt.handle().clone(),
            remote: fake.clone(),
            cancel,
        });
        let mut script = Script {
            lines: [A.to_string()].into(),
            prompts: Vec::new(),
        };
        let code = shell.run_prompt_with(&mut script, false, Some(Arc::new(Pane::default())));
        assert!(matches!(code, Err(ShellError::Fatal(_))), "{code:?}");
        assert!(session.lock().unwrap().interrupted);
        // The run was stopping: the request never left.
        assert!(fake.asked.lock().unwrap().is_empty());
    }

    /// What the fake server answers next.
    enum Reply {
        Ack,
        Nack(u32),
        /// Never answers.
        Hang,
    }

    /// Stands in for the server: records each request (the changes of a
    /// `Change`, `None` for any other) and answers from a queue, `Ack`
    /// when it is empty.
    #[derive(Default)]
    struct Fake {
        asked: Mutex<Vec<Option<Vec<Change>>>>,
        replies: Mutex<VecDeque<Reply>>,
    }

    impl Remote for Fake {
        fn ask(
            &self,
            req: RemoteRequest,
        ) -> Pin<Box<dyn Future<Output = anyhow::Result<RemoteOutcome>> + Send + '_>> {
            let changes = match req {
                RemoteRequest::Change(c) => Some(c),
                _ => None,
            };
            let n = changes.as_ref().map_or(0, Vec::len);
            self.asked.lock().unwrap().push(changes);
            let reply = self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Reply::Ack);
            Box::pin(async move {
                match reply {
                    Reply::Ack => Ok(RemoteOutcome::Applied(
                        (1..=n).map(|i| format!("applied {i}")).collect(),
                    )),
                    Reply::Nack(change) => Err(Nacked {
                        change,
                        reason: "not found".into(),
                    }
                    .into()),
                    Reply::Hang => std::future::pending().await,
                }
            })
        }
    }

    /// Typed lines, then end of input; keeps every prompt it showed.
    struct Script {
        lines: VecDeque<String>,
        prompts: Vec<String>,
    }

    impl LineSource for Script {
        fn read_line(&mut self, prompt: &str) -> Result<Option<String>, ShellError> {
            self.prompts.push(prompt.to_string());
            Ok(self.lines.pop_front())
        }
    }

    /// Collects what the shell writes, by kind.
    #[derive(Default)]
    struct Pane {
        normal: Mutex<String>,
        error: Mutex<String>,
    }

    impl PromptOutput for Pane {
        fn write(&self, kind: OutputKind, bytes: &[u8]) -> io::Result<()> {
            let text = match kind {
                OutputKind::Normal => &self.normal,
                OutputKind::Error => &self.error,
            };
            text.lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(bytes));
            Ok(())
        }
    }

    struct Ran {
        code: esh::HandlerResult,
        normal: String,
        error: String,
        prompts: Vec<String>,
        asked: Vec<Option<Vec<Change>>>,
        session: Arc<Mutex<Session>>,
    }

    impl Ran {
        fn group_len(&self) -> Option<usize> {
            self.session.lock().unwrap().group.as_ref().map(Group::len)
        }

        fn ok(&self) -> bool {
            matches!(self.code, Ok(c) if c == ExitCode::SUCCESS)
        }
    }

    /// Runs `lines` at the prompt of server `s`, as the CLI does: on this
    /// thread, with a runtime's handle. With `ctrl_c`, another thread
    /// presses Ctrl-C as soon as a command runs.
    fn run_on(
        server: &str,
        lines: &[&str],
        interactive: bool,
        replies: Vec<Reply>,
        ctrl_c: bool,
        quiet: bool,
    ) -> Ran {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let fake = Arc::new(Fake {
            replies: Mutex::new(replies.into()),
            ..Fake::default()
        });
        let cancel = Cancel::default();
        let presser = ctrl_c.then(|| {
            let cancel = cancel.clone();
            std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(30);
                while !cancel.cancel() {
                    assert!(Instant::now() < deadline, "no command ran");
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
        });
        let (shell, session) = build(Parts {
            server: server.into(),
            quiet,
            interactive,
            handle: rt.handle().clone(),
            remote: fake.clone(),
            cancel,
        });
        let mut script = Script {
            lines: lines.iter().map(|l| (*l).to_string()).collect(),
            prompts: Vec::new(),
        };
        let pane = Arc::new(Pane::default());
        let code = shell.run_prompt_with(&mut script, interactive, Some(pane.clone()));
        if let Some(p) = presser {
            p.join().unwrap();
        }
        let asked = std::mem::take(&mut *fake.asked.lock().unwrap());
        let normal = pane.normal.lock().unwrap().clone();
        let error = pane.error.lock().unwrap().clone();
        Ran {
            code,
            normal,
            error,
            prompts: script.prompts,
            asked,
            session,
        }
    }

    fn run(lines: &[&str], interactive: bool, replies: Vec<Reply>) -> Ran {
        run_on("s", lines, interactive, replies, false, false)
    }

    const A: &str = "export add a:~/A";
    const B: &str = "export add b:~/B";
    /// A change the server refuses when it has nothing to remove.
    const GONE: &str = "export remove gone";

    fn sizes(asked: &[Option<Vec<Change>>]) -> Vec<Option<usize>> {
        asked.iter().map(|a| a.as_ref().map(Vec::len)).collect()
    }

    #[test]
    fn a_change_outside_a_group_is_sent_at_once() {
        let ran = run(&[A], true, vec![]);
        assert_eq!(sizes(&ran.asked), [Some(1)]);
        assert!(ran.error.contains("applied 1\n"), "{}", ran.error);
        assert!(ran.ok());
        assert_eq!(ran.group_len(), None);
    }

    /// esh leaves `~` alone, so a path under this machine's home was
    /// typed that way and is sent as it is (ADR-0060).
    #[test]
    fn a_path_under_the_local_home_is_sent_at_the_prompt() {
        let home = irsync_engine::config::paths::home_dir().expect("a home directory");
        let line = format!("export add 'p:{}/x'", home.display());
        let ran = run(
            &[line.as_str(), "begin", line.as_str(), "commit"],
            true,
            vec![],
        );
        assert!(
            !ran.error.contains("looks like your own home"),
            "{}",
            ran.error
        );
        assert_eq!(sizes(&ran.asked), [Some(1), Some(1)]);
        assert!(ran.ok(), "{}", ran.error);
    }

    #[test]
    fn begin_queues_and_commit_sends_one_request() {
        let ran = run(&["begin", A, B, "pending", "commit"], true, vec![]);
        let all = format!("{}{}", ran.normal, ran.error);
        assert!(all.contains("queued (1)\n"), "{all}");
        assert!(all.contains("queued (2)\n"), "{all}");
        assert!(
            ran.normal
                .contains("1  export add a:~/A\n2  export add b:~/B\n"),
            "{}",
            ran.normal
        );
        assert_eq!(sizes(&ran.asked), [Some(2)]);
        assert!(ran.error.contains("applied 2\n"), "{}", ran.error);
        assert!(ran.prompts.contains(&"s (begin, 2)> ".to_string()));
        assert_eq!(ran.prompts.last().unwrap(), "s> ");
        assert_eq!(ran.group_len(), None);
        assert!(ran.ok());
    }

    #[test]
    fn a_nack_keeps_the_group_and_names_the_line() {
        let ran = run(
            &["begin", A, GONE, "commit", "pending"],
            true,
            vec![Reply::Nack(2)],
        );
        assert!(
            ran.error
                .contains("irsync remote: change 2 (export remove gone): not found\n"),
            "{}",
            ran.error
        );
        assert!(
            ran.normal.contains("2  export remove gone\n"),
            "{}",
            ran.normal
        );
        assert_eq!(ran.group_len(), Some(2));
    }

    const FAILED: &str = "irsync remote: a line in this group failed; discard it and start again";

    #[test]
    fn a_mistyped_line_in_a_piped_group_blocks_commit() {
        let ran = run(&["begin", A, "exprot list", "commit"], false, vec![]);
        assert!(ran.error.contains(FAILED), "{}", ran.error);
        assert!(ran.asked.is_empty());
        assert!(matches!(ran.code, Ok(c) if c == ExitCode::from(1)));
    }

    #[test]
    fn an_interactive_typo_does_not_block_commit() {
        let ran = run(&["begin", A, "exprot list", "commit"], true, vec![]);
        assert!(!ran.error.contains(FAILED), "{}", ran.error);
        assert_eq!(sizes(&ran.asked), [Some(1)]);
    }

    #[test]
    fn piped_end_of_input_with_a_group_is_an_error() {
        let ran = run(&["begin", A], false, vec![]);
        assert_eq!(ran.session.lock().unwrap().unfinished, Some(1));
        assert!(
            ran.error
                .contains("irsync remote: input ended with 1 change not committed\n"),
            "{}",
            ran.error
        );
        assert!(ran.asked.is_empty());
    }

    fn warnings(ran: &Ran, n: &str) -> usize {
        ran.error
            .matches(&format!(
                "{n} not committed; type exit again to drop them\n"
            ))
            .count()
    }

    #[test]
    fn exit_warns_once_then_leaves() {
        let ran = run(&["begin", A, "exit", "exit", "pending"], true, vec![]);
        assert_eq!(warnings(&ran, "1 change"), 1, "{}", ran.error);
        // `pending` after the second `exit` never ran.
        assert!(!ran.normal.contains("1  export add"), "{}", ran.normal);
        assert!(ran.ok());
        assert!(ran.asked.is_empty());
    }

    #[test]
    fn a_new_change_warns_again() {
        let ran = run(
            &["begin", A, "exit", B, "exit", "exit", "pending"],
            true,
            vec![],
        );
        assert_eq!(warnings(&ran, "1 change"), 1, "{}", ran.error);
        assert_eq!(warnings(&ran, "2 changes"), 1, "{}", ran.error);
        assert!(!ran.normal.contains("1  export add"), "{}", ran.normal);
    }

    #[test]
    fn a_cancelled_commit_keeps_the_group() {
        let ran = run_on(
            "s",
            &["begin", A, B, "commit", "pending"],
            true,
            vec![Reply::Hang],
            true,
            false,
        );
        assert!(
            ran.error.contains(
                "irsync remote: interrupted; not known whether s applied the group, \
                 which is still open\n"
            ),
            "{}",
            ran.error
        );
        assert!(
            ran.normal.contains("2  export add b:~/B\n"),
            "{}",
            ran.normal
        );
        assert_eq!(ran.group_len(), Some(2));
        assert_eq!(sizes(&ran.asked), [Some(2)]);
    }

    #[test]
    fn ctrl_c_during_a_command_returns_to_the_prompt() {
        let ran = run_on(
            "s",
            &["index photos", "pending"],
            true,
            vec![Reply::Hang],
            true,
            false,
        );
        assert!(
            ran.error
                .contains("irsync: indexing goes on on s; see irsync remote s index\n"),
            "{}",
            ran.error
        );
        // The prompt went on to `pending`.
        assert!(ran.normal.contains("no group is open\n"), "{}", ran.normal);
        assert!(ran.ok());
    }

    #[test]
    fn piped_ctrl_c_ends_the_input() {
        let ran = run_on(
            "s",
            &["begin", A, "show", "pending"],
            false,
            vec![Reply::Hang],
            true,
            false,
        );
        assert!(
            matches!(ran.code, Err(ShellError::Fatal(_))),
            "{:?}",
            ran.code
        );
        assert!(ran.session.lock().unwrap().interrupted);
        assert!(!ran.normal.contains("1  export add"), "{}", ran.normal);
        assert_eq!(ran.group_len(), Some(1));
    }

    #[test]
    fn begin_commit_discard_errors() {
        let ran = run(
            &[
                "commit", "discard", "pending", "begin", "begin", "pending", "discard", "pending",
            ],
            true,
            vec![],
        );
        for copy in [
            "irsync remote: no group is open: changes apply at once\n",
            "irsync remote: no group is open\n",
            "irsync remote: a group is already open; commit or discard it first\n",
            "dropped 0 changes\n",
        ] {
            assert!(ran.error.contains(copy), "{copy:?} in {}", ran.error);
        }
        assert_eq!(
            ran.normal,
            "no group is open\nno changes queued\nno group is open\n"
        );
        assert!(ran.asked.is_empty());
    }

    #[test]
    fn a_read_in_a_group_says_what_is_not_sent() {
        let ran = run(&["begin", A, B, "show"], true, vec![]);
        assert!(
            ran.error.contains("note: 2 changes queued, not on s yet\n"),
            "{}",
            ran.error
        );
        assert_eq!(sizes(&ran.asked), [None]);
        assert_eq!(ran.group_len(), Some(2));
    }

    #[test]
    fn the_prompt_shows_the_server_escaped() {
        let ran = run_on("a\x1bb", &["begin"], true, vec![], false, false);
        assert!(
            ran.prompts.iter().all(|p| !p.contains('\x1b')),
            "{:?}",
            ran.prompts
        );
        assert!(ran.prompts.last().unwrap().ends_with(" (begin, 0)> "));
    }

    #[test]
    fn quiet_leaves_out_the_status_lines() {
        let ran = run_on("s", &["begin", A, "commit"], true, vec![], false, true);
        assert_eq!(ran.error, "");
        assert_eq!(sizes(&ran.asked), [Some(1)]);
        assert!(ran.ok());
    }

    #[test]
    fn interrupted_text_counts_the_queued_changes() {
        let mut s = Session::default();
        assert_eq!(
            s.interrupted_text("s"),
            "irsync remote: interrupted with 0 changes not committed"
        );
        s.group = Some(Group::new());
        let change = Change::default();
        s.group
            .as_mut()
            .unwrap()
            .push("s", change, "x".into())
            .unwrap();
        assert_eq!(
            s.interrupted_text("s"),
            "irsync remote: interrupted with 1 change not committed"
        );
        s.cut_off = Some(CutOff::Commit);
        let text = s.interrupted_text("a\x1bb");
        assert!(!text.contains('\x1b'), "{text:?}");
        assert!(
            text.starts_with(
                "irsync remote: interrupted with 1 change queued; not known whether a"
            ),
            "{text:?}"
        );
        assert!(text.ends_with("b applied them"), "{text:?}");
    }

    #[test]
    fn a_cut_off_piped_commit_says_it_once() {
        let ran = run_on(
            "s",
            &["begin", A, B, "commit"],
            false,
            vec![Reply::Hang],
            true,
            false,
        );
        assert!(
            matches!(ran.code, Err(ShellError::Fatal(_))),
            "{:?}",
            ran.code
        );
        assert!(!ran.error.contains("not known"), "{}", ran.error);
        let s = ran.session.lock().unwrap();
        assert!(s.interrupted && s.cut_off == Some(CutOff::Commit));
        assert_eq!(
            s.interrupted_text("s"),
            "irsync remote: interrupted with 2 changes queued; not known whether s applied them"
        );
    }

    /// ADR-0060 Risks: a commit cut off, then retried, gets a clear answer.
    #[test]
    fn a_retried_commit_gets_a_clear_answer() {
        let ran = run_on(
            "s",
            &["begin", GONE, B, "commit", "commit", "pending"],
            true,
            vec![Reply::Hang, Reply::Nack(1)],
            true,
            false,
        );
        assert!(
            ran.error.contains("not known whether s applied the group"),
            "{}",
            ran.error
        );
        assert!(
            ran.error
                .contains("irsync remote: change 1 (export remove gone): not found\n"),
            "{}",
            ran.error
        );
        assert_eq!(sizes(&ran.asked), [Some(2), Some(2)]);
        assert!(
            ran.normal.contains("2  export add b:~/B\n"),
            "{}",
            ran.normal
        );
        assert_eq!(ran.group_len(), Some(2));
    }

    #[test]
    fn piped_end_of_input_with_an_empty_group_is_an_error() {
        let ran = run(&["begin"], false, vec![]);
        assert_eq!(ran.session.lock().unwrap().unfinished, Some(0));
    }

    #[test]
    fn the_interrupted_line_is_told_once() {
        let mut s = Session::default();
        assert_eq!(
            s.tell_interrupted("s").as_deref(),
            Some("irsync remote: interrupted with 0 changes not committed")
        );
        assert_eq!(s.tell_interrupted("s"), None);
    }

    /// #981: a commit that Ctrl-C stopped before it went out sent nothing,
    /// so it says "not committed", not "not known".
    #[test]
    fn a_commit_stopped_before_it_is_sent_is_not_cut_off() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let fake = Arc::new(Fake::default());
        let cancel = Cancel::default();
        let (shell, session) = build(Parts {
            server: "s".into(),
            quiet: false,
            interactive: false,
            handle: rt.handle().clone(),
            remote: fake.clone(),
            cancel: cancel.clone(),
        });
        let mut script = Script {
            lines: ["begin", A].map(str::to_string).into(),
            prompts: Vec::new(),
        };
        let pane = Arc::new(Pane::default());
        let code = shell.run_prompt_with(&mut script, false, Some(pane.clone()));
        assert!(code.is_ok(), "{code:?}");
        // Ctrl-C between lines, then the script's commit.
        assert!(!cancel.stop());
        let mut script = Script {
            lines: ["commit".to_string()].into(),
            prompts: Vec::new(),
        };
        let code = shell.run_prompt_with(&mut script, false, Some(pane));
        assert!(matches!(code, Err(ShellError::Fatal(_))), "{code:?}");
        assert!(fake.asked.lock().unwrap().is_empty());
        let s = session.lock().unwrap();
        assert!(s.interrupted);
        assert_eq!(s.cut_off, None);
        assert_eq!(
            s.interrupted_text("s"),
            "irsync remote: interrupted with 1 change not committed"
        );
    }

    /// #981: one change sent outside a group and cut off may have applied.
    #[test]
    fn a_cut_off_piped_change_may_have_applied() {
        let ran = run_on("s", &[A], false, vec![Reply::Hang], true, false);
        assert!(
            matches!(ran.code, Err(ShellError::Fatal(_))),
            "{:?}",
            ran.code
        );
        let s = ran.session.lock().unwrap();
        assert_eq!(s.cut_off, Some(CutOff::Change));
        assert_eq!(
            s.interrupted_text("s"),
            "irsync remote: interrupted; not known whether s applied the change"
        );
    }

    #[test]
    fn a_cut_off_change_at_a_terminal_may_have_applied() {
        let ran = run_on("s", &[A], true, vec![Reply::Hang], true, false);
        assert!(
            ran.error
                .contains("irsync remote: interrupted; not known whether s applied the change\n"),
            "{}",
            ran.error
        );
    }
}
