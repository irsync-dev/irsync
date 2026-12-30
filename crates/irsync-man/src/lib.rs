//! The manual pages of irsync and fileset, as `irsync man` and
//! `fileset man` show them (#546).
//!
//! On Unix the man pages are installed with the programs, so the command
//! runs `man`; `--html` opens the HTML copy in the offline book every
//! release ships. Windows has no man. There the command opens the HTML copy
//! in the default browser, or, with no desktop to show it on (a session over
//! SSH), when the output is not a terminal, or when the HTML is missing,
//! prints the page as text, which the Windows build carries in the binary
//! (`pages/`, made by
//! `tools/build-man.sh --format text --platform windows`).
//!
//! This crate depends on no other irsync crate, so fileset can use it and
//! stay apart from irsync. It starts programs (`man`, `more.com`,
//! `explorer.exe`, `xdg-open`, `open`) and makes no system call of its
//! own.

#![deny(unsafe_code)]

use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where the manual is when no page can be shown here.
pub const BOOK: &str = "https://irsync.org/book/";

/// A manual page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Page {
    /// irsync(1), the irsync command
    Irsync,
    /// irsync.toml(5), irsync's config file
    #[value(name = "irsync.toml")]
    IrsyncToml,
    /// fileset(1), the fileset command
    Fileset,
}

impl Page {
    /// The name `man` takes, such as `irsync.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Page::Irsync => "irsync",
            Page::IrsyncToml => "irsync.toml",
            Page::Fileset => "fileset",
        }
    }

    /// The manual section: 1 for a command, 5 for a file format.
    pub fn section(self) -> &'static str {
        match self {
            Page::Irsync | Page::Fileset => "1",
            Page::IrsyncToml => "5",
        }
    }

    /// The page's file name without an extension, such as `irsync.toml.5`:
    /// the HTML copy adds `.html`, the text `.txt`.
    pub fn file_stem(self) -> String {
        format!("{}.{}", self.name(), self.section())
    }

    /// The page as text, on Windows; `None` elsewhere, where `man` shows
    /// the installed page.
    pub fn text(self) -> Option<&'static str> {
        #[cfg(windows)]
        {
            Some(match self {
                Page::Irsync => include_str!("../pages/irsync.1.txt"),
                Page::IrsyncToml => include_str!("../pages/irsync.toml.5.txt"),
                Page::Fileset => include_str!("../pages/fileset.1.txt"),
            })
        }
        #[cfg(not(windows))]
        {
            None
        }
    }
}

/// The arguments of `man`, the same in irsync and fileset.
#[derive(Debug, clap::Args)]
pub struct ManArgs {
    /// The page to show; default: this program's own
    #[arg(value_enum)]
    pub page: Option<Page>,
    /// Open the page as HTML in the default browser
    #[arg(long)]
    pub html: bool,
}

/// The command line with `--man`, `help --man` and `help --full` as the
/// first words turned into `man`, so the four ask for the same.
pub fn rewrite_args(mut argv: Vec<OsString>) -> Vec<OsString> {
    let word = |i: usize| argv.get(i).and_then(|a| a.to_str());
    match (word(1), word(2)) {
        (Some("--man"), _) => argv[1] = "man".into(),
        (Some("help"), Some("--man" | "--full")) => {
            argv.remove(1);
            argv[1] = "man".into();
        }
        _ => {}
    }
    argv
}

/// Shows the page `args` asks for, or `default`; `program` names the
/// program in messages. Returns the exit code.
pub fn run(args: &ManArgs, default: Page, program: &str) -> i32 {
    let page = args.page.unwrap_or(default);
    let html = std::env::current_exe()
        .ok()
        .and_then(|exe| find_html(&exe, page));
    if cfg!(windows) {
        show_on_windows(page, args.html, html.as_deref(), program)
    } else {
        show_on_unix(page, args.html, html.as_deref(), program)
    }
}

fn show_on_unix(page: Page, want_html: bool, html: Option<&Path>, program: &str) -> i32 {
    if want_html {
        return match html {
            Some(p) => open_html(p, program),
            None => no_html(page, program),
        };
    }
    match Command::new("man")
        .arg(page.section())
        .arg(page.name())
        .status()
    {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            eprintln!("{program}: cannot run man: {e}");
            match html {
                Some(p) => open_html(p, program),
                None => {
                    eprintln!("{program}: the manual is online: {BOOK}");
                    1
                }
            }
        }
    }
}

fn show_on_windows(page: Page, want_html: bool, html: Option<&Path>, program: &str) -> i32 {
    let terminal = std::io::stdout().is_terminal();
    if want_html || (terminal && !over_ssh()) {
        match html {
            Some(p) => {
                let code = open_html(p, program);
                if code == 0 || want_html {
                    return code;
                }
            }
            None if want_html => return no_html(page, program),
            None => {}
        }
    }
    print_text(page, terminal, program)
}

/// A session over SSH has no desktop to open a browser on, whatever the
/// system: OpenSSH sets these for the commands it runs.
fn over_ssh() -> bool {
    std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_CLIENT").is_some()
}

/// Where the HTML copy of `page` may be, for the program at `exe`: in
/// `doc` beside it (the Windows install and an unpacked release), or in
/// `share/doc/irsync` beside its `bin` (`~/.local` and `/usr`): in
/// `book/man` there, the man pages of the offline book (ADR-0051).
pub fn html_candidates(exe: &Path, page: Page) -> Vec<PathBuf> {
    let file = Path::new("book")
        .join("man")
        .join(format!("{}.html", page.file_stem()));
    let Some(dir) = exe.parent() else {
        return Vec::new();
    };
    let mut v = vec![dir.join("doc").join(&file)];
    if let Some(prefix) = dir.parent() {
        v.push(prefix.join("share").join("doc").join("irsync").join(&file));
    }
    v
}

/// The first HTML copy of `page` that exists, for the program at `exe`
/// and, on Unix, for the file a link at `exe` points to.
fn find_html(exe: &Path, page: Page) -> Option<PathBuf> {
    let mut exes = vec![exe.to_path_buf()];
    // A link to the program (Homebrew's, winget's) leads to the folder of the
    // release it came from.
    if let Ok(real) = exe.canonicalize() {
        exes.push(without_verbatim_prefix(real));
    }
    exes.iter()
        .flat_map(|e| html_candidates(e, page))
        .find(|p| p.is_file())
}

/// `path` without the `\\?\` Windows puts before a canonical path on a
/// drive, which a browser may not take. Any other path stays as it is.
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    let on_drive = path
        .to_str()
        .and_then(|s| s.strip_prefix(r"\\?\"))
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
        .map(PathBuf::from);
    on_drive.unwrap_or(path)
}

/// Opens `path` with the program the desktop opens HTML with.
fn open_html(path: &Path, program: &str) -> i32 {
    // explorer.exe hands the file to the default browser and exits at once,
    // with an exit code that says nothing. xdg-open is Linux's and the BSDs',
    // open macOS's.
    let openers: &[&str] = if cfg!(windows) {
        &["explorer.exe"]
    } else {
        &["xdg-open", "open"]
    };
    for opener in openers {
        let child = Command::new(opener)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else { continue };
        if !cfg!(windows) && !child.wait().is_ok_and(|s| s.success()) {
            continue;
        }
        eprintln!("{program}: opened {}", path.display());
        return 0;
    }
    eprintln!(
        "{program}: cannot open {}; open it in a browser yourself",
        path.display()
    );
    1
}

fn no_html(page: Page, program: &str) -> i32 {
    eprintln!(
        "{program}: the HTML copy of {}({}) is not installed beside {program}; the manual is online: {BOOK}",
        page.name(),
        page.section()
    );
    1
}

/// Prints the built-in text, through `more` on a terminal.
fn print_text(page: Page, terminal: bool, program: &str) -> i32 {
    let Some(text) = page.text() else {
        eprintln!(
            "{program}: this build has no text of {}({}); the manual is online: {BOOK}",
            page.name(),
            page.section()
        );
        return 1;
    };
    if terminal {
        let more = Command::new("more.com").stdin(Stdio::piped()).spawn();
        if let Ok(mut more) = more {
            if let Some(mut stdin) = more.stdin.take() {
                // more shows its input in the console's code page; a reader
                // who quits early closes the pipe, which is no failure.
                let _ = stdin.write_all(console_text(text).as_bytes());
            }
            return match more.wait() {
                Ok(_) => 0,
                Err(e) => {
                    eprintln!("{program}: more: {e}");
                    1
                }
            };
        }
    }
    let mut out = std::io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => 0,
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => 0,
        Err(e) => {
            eprintln!("{program}: cannot write the page: {e}");
            1
        }
    }
}

/// `text` in plain ASCII, which every console code page shows: typographic
/// quotes, dashes and ellipses become their ASCII forms, anything else a `?`.
pub fn console_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            c if c.is_ascii() => out.push(c),
            '\u{201C}' | '\u{201D}' | '\u{201E}' => out.push('"'),
            '\u{2018}' | '\u{2019}' => out.push('\''),
            '\u{2013}' | '\u{2014}' | '\u{2212}' => out.push('-'),
            '\u{2026}' => out.push_str("..."),
            '\u{2192}' => out.push_str("->"),
            '\u{2190}' => out.push_str("<-"),
            '\u{00A0}' => out.push(' '),
            '\u{00D7}' => out.push('x'),
            _ => out.push('?'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        man: ManArgs,
    }

    fn args(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_four_spellings_mean_man() {
        for line in [
            &["irsync", "man", "irsync.toml"][..],
            &["irsync", "--man", "irsync.toml"],
            &["irsync", "help", "--man", "irsync.toml"],
            &["irsync", "help", "--full", "irsync.toml"],
        ] {
            assert_eq!(
                rewrite_args(args(line)),
                args(&["irsync", "man", "irsync.toml"]),
                "{line:?}"
            );
        }
    }

    #[test]
    fn other_lines_stay() {
        for line in [
            &["irsync"][..],
            &["irsync", "help"],
            &["irsync", "-v", "--man"],
            &["irsync", "src/", "--man"],
            &["irsync", "help", "sync"],
        ] {
            assert_eq!(rewrite_args(args(line)), args(line), "{line:?}");
        }
    }

    #[test]
    fn pages_by_name() {
        let page = |w: &str| Cli::try_parse_from(["x", w]).map(|c| c.man.page);
        assert_eq!(page("irsync").unwrap(), Some(Page::Irsync));
        assert_eq!(page("irsync.toml").unwrap(), Some(Page::IrsyncToml));
        assert_eq!(page("fileset").unwrap(), Some(Page::Fileset));
        assert!(page("rsync").is_err());
        let none = Cli::try_parse_from(["x", "--html"]).unwrap();
        assert_eq!(none.man.page, None);
        assert!(none.man.html);
    }

    #[test]
    fn file_names() {
        assert_eq!(Page::Irsync.file_stem(), "irsync.1");
        assert_eq!(Page::IrsyncToml.file_stem(), "irsync.toml.5");
        assert_eq!(Page::Fileset.file_stem(), "fileset.1");
    }

    #[test]
    fn html_beside_the_program_or_under_share() {
        let exe = Path::new("home").join(".local").join("bin").join("irsync");
        assert_eq!(
            html_candidates(&exe, Page::IrsyncToml),
            vec![
                Path::new("home/.local/bin/doc/book/man/irsync.toml.5.html")
                    .components()
                    .collect::<PathBuf>(),
                Path::new("home/.local/share/doc/irsync/book/man/irsync.toml.5.html")
                    .components()
                    .collect::<PathBuf>(),
            ]
        );
    }

    #[test]
    fn finds_the_first_html_that_exists() {
        let dir = std::env::temp_dir().join(format!("irsync-man-test-{}", std::process::id()));
        let bin = dir.join("bin");
        let share = dir.join("share").join("doc").join("irsync");
        let man = Path::new("book").join("man");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(share.join(&man)).unwrap();
        let exe = bin.join("irsync");
        assert_eq!(find_html(&exe, Page::Irsync), None);
        // Where releases before the book put it: not looked at any more.
        std::fs::write(share.join("irsync.1.html"), "x").unwrap();
        assert_eq!(find_html(&exe, Page::Irsync), None);
        std::fs::write(share.join(&man).join("irsync.1.html"), "x").unwrap();
        assert_eq!(
            find_html(&exe, Page::Irsync),
            Some(share.join(&man).join("irsync.1.html"))
        );
        std::fs::create_dir_all(bin.join("doc").join(&man)).unwrap();
        std::fs::write(bin.join("doc").join(&man).join("irsync.1.html"), "x").unwrap();
        assert_eq!(
            find_html(&exe, Page::Irsync),
            Some(bin.join("doc").join(&man).join("irsync.1.html"))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn verbatim_prefix_goes_only_before_a_drive() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(without_verbatim_prefix(p(r"\\?\C:\x\doc")), p(r"C:\x\doc"));
        assert_eq!(
            without_verbatim_prefix(p(r"\\?\UNC\server\share")),
            p(r"\\?\UNC\server\share")
        );
        assert_eq!(without_verbatim_prefix(p("/usr/bin")), p("/usr/bin"));
    }

    #[test]
    fn console_text_is_ascii() {
        let s = console_text(
            "\u{201C}Clean up\u{201D} \u{2013} it\u{2019}s\u{2026} a\u{2192}b \u{00E9}",
        );
        assert_eq!(s, "\"Clean up\" - it's... a->b ?");
    }

    #[test]
    fn text_on_windows_only() {
        for page in [Page::Irsync, Page::IrsyncToml, Page::Fileset] {
            let text = page.text();
            assert_eq!(text.is_some(), cfg!(windows), "{page:?}");
            if let Some(t) = text {
                assert!(t.starts_with("NAME\n"), "{page:?}");
            }
        }
    }
}
