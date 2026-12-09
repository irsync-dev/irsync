//! `irsync man` (#546): `man`, `--man`, `help --man` and `help --full`
//! show the same page. On Unix that is `man SECTION NAME`; on Windows,
//! with the output not a terminal, the text built into the binary.

mod common;

use common::irsync_bin_env;

const SPELLINGS: [&[&str]; 4] = [
    &["man"],
    &["--man"],
    &["help", "--man"],
    &["help", "--full"],
];

/// Each spelling, with `page` after it when one is given.
fn lines(page: Option<&'static str>) -> Vec<Vec<&'static str>> {
    SPELLINGS
        .iter()
        .map(|s| s.iter().copied().chain(page).collect())
        .collect()
}

#[cfg(windows)]
#[test]
fn prints_the_built_in_text_when_not_on_a_terminal() {
    let home = tempfile::tempdir().unwrap();
    for (page, name) in [
        (None, "irsync - "),
        (Some("irsync.toml"), "irsync.toml - "),
        (Some("fileset"), "fileset - "),
    ] {
        let outs: Vec<Vec<u8>> = lines(page)
            .iter()
            .map(|args| {
                // Not irsync_bin_env: it reads the output only once irsync
                // has ended, and a whole page fills the pipe before that.
                let o = common::irsync_command(home.path())
                    .args(args)
                    .output()
                    .unwrap();
                assert!(o.status.success(), "{args:?}: {o:?}");
                o.stdout
            })
            .collect();
        assert!(outs.windows(2).all(|w| w[0] == w[1]), "{page:?}");
        let text = String::from_utf8(outs[0].clone()).unwrap();
        assert!(text.starts_with("NAME\n\n"), "{page:?}: {text:.80}");
        assert!(text.contains(name), "{page:?}");
    }
}

#[cfg(unix)]
#[test]
fn runs_man_with_the_section_and_name() {
    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join("fakebin");
    std::fs::create_dir(&bin).unwrap();
    let log = home.path().join("man.log");
    let man = bin.join("man");
    std::fs::write(
        &man,
        format!("#!/bin/sh\necho \"$*\" >> '{}'\n", log.display()),
    )
    .unwrap();
    let chmod = std::process::Command::new("chmod")
        .arg("+x")
        .arg(&man)
        .status()
        .unwrap();
    assert!(chmod.success());
    let path = std::path::PathBuf::from(format!("{}:/usr/bin:/bin", bin.display()));
    let mut want = String::new();
    for (page, line) in [
        (None, "1 irsync"),
        (Some("irsync.toml"), "5 irsync.toml"),
        (Some("fileset"), "1 fileset"),
    ] {
        for args in lines(page) {
            let o = irsync_bin_env(home.path(), None, &[("PATH", &path)], &args);
            assert!(o.status.success(), "{args:?}: {o:?}");
            want.push_str(line);
            want.push('\n');
        }
    }
    assert_eq!(std::fs::read_to_string(&log).unwrap(), want);
}

#[test]
fn html_without_an_installed_copy_points_to_the_book() {
    // The test binary has no doc/ beside it, nor a share/doc/irsync.
    let home = tempfile::tempdir().unwrap();
    let o = irsync_bin_env(home.path(), None, &[], &["man", "--html", "irsync.toml"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("irsync.toml(5) is not installed"), "{err}");
    assert!(err.contains("https://irsync.org/book/"), "{err}");
}

#[test]
fn an_unknown_page_is_a_usage_error() {
    let home = tempfile::tempdir().unwrap();
    let o = irsync_bin_env(home.path(), None, &[], &["man", "rsync"]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("irsync.toml"));
}
