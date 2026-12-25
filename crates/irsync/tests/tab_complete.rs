//! `irsync --tab-complete WORD...` (#967, ADR-0070): what the completion
//! scripts ask on each Tab. The first line is `files` when a local path can go
//! at the cursor, else `-`; each further line is one match.

mod common;

use std::path::Path;

const ID: &str = "37777ebe8edf9ca964925ce9b6467ab0f93fa231090bca6beffd4cc57562079d";

/// A home whose config has two servers, a client and two exports.
fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let path = common::fixture::toml_value("/srv/photos");
    config(
        home.path(),
        &format!(
            "[servers.myserver]\nendpoint_id = \"{ID}\"\n\
             [servers.nas]\nendpoint_id = \"{ID}\"\n\
             [clients.laptop]\nclient_id = \"{ID}\"\n\
             [exports.photos]\npath = {path}\n\
             [exports.\"www.example.com\"]\npath = {path}\n"
        ),
    );
    home
}

fn config(home: &Path, text: &str) {
    let file = common::bin::locations(home).config.unwrap();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    irsync_engine::fs::private::write(file, format!("config_version = 2\n{text}")).unwrap();
}

/// The lines irsync answers for `irsync WORDS`, the cursor at the end of the
/// last word. Checks that it says nothing on stderr.
fn ask(home: &Path, words: &[&str]) -> Vec<String> {
    let out = common::irsync_command(home)
        .args(["--tab-complete", "irsync"])
        .args(words)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && err.is_empty(), "{words:?}: {err}");
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(String::from)
        .collect()
}

#[track_caller]
fn offers(home: &Path, words: &[&str], want: &[&str]) {
    assert_eq!(ask(home, words), want, "irsync {words:?}");
}

#[test]
fn a_sync_operand_is_a_server_or_a_file() {
    let h = home();
    offers(h.path(), &["my"], &["files", "myserver:"]);
    offers(h.path(), &["-av", "photos/", "n"], &["files", "nas:"]);
    offers(h.path(), &["sync", "n"], &["files", "nas:"]);
}

#[test]
fn nothing_is_offered_on_the_server() {
    let h = home();
    offers(h.path(), &["myserver:"], &["-"]);
    offers(h.path(), &["myserver:ph"], &["-"]);
    offers(h.path(), &["list", "myserver:"], &["-"]);
}

#[test]
fn names_come_from_the_config() {
    let h = home();
    let servers: &[&str] = &["-", "myserver", "nas"];
    let exports: &[&str] = &["-", "photos", "www.example.com"];
    for (words, want) in [
        (&["list", ""][..], &["-", "myserver:", "nas:"][..]),
        (&["remote", ""], servers),
        (&["update", ""], servers),
        (&["server", "remove", ""], servers),
        (&["server", "rm", ""], servers),
        (&["server", "rename", ""], servers),
        (&["client", "remove", ""], &["-", "laptop"]),
        (&["client", "rename", ""], &["-", "laptop"]),
        (&["client", "set", ""], &["-", "laptop"]),
        (&["export", "remove", ""], exports),
        (&["export", "rename", ""], exports),
        (&["export", "set", ""], exports),
        (&["index", "--export", ""], exports),
        (&["index", "--export=p"], &["-", "--export=photos"]),
        (&["grant", "add", ""], exports),
        (&["grant", "remove", ""], exports),
        (&["grant", "add", "photos", "l"], &["files", "laptop"]),
        (&["grant", "remove", "photos", "l"], &["files", "laptop"]),
        (
            &["grant", "list", ""],
            &["-", "photos", "www.example.com", "laptop"],
        ),
    ] {
        offers(h.path(), words, want);
    }
}

#[test]
fn a_new_name_is_not_completed() {
    let h = home();
    offers(h.path(), &["server", "rename", "nas", ""], &["-"]);
}

#[test]
fn config_keys_hold_the_saved_names() {
    let h = home();
    offers(
        h.path(),
        &["config", "set", "daemon.li"],
        &["-", "daemon.listen"],
    );
    offers(
        h.path(),
        &["config", "get", "servers.nas.rel"],
        &["-", "servers.nas.relay"],
    );
    // As `config get` wants it: a name with a dot is quoted.
    offers(
        h.path(),
        &["config", "get", "exports.\"www.example.com\".pa"],
        &["-", "exports.\"www.example.com\".path"],
    );
}

#[test]
fn a_table_can_be_removed_but_not_set() {
    let h = home();
    offers(
        h.path(),
        &["config", "remove", "clients.laptop"],
        &[
            "-",
            "clients.laptop",
            "clients.laptop.client_id",
            "clients.laptop.all_exports",
            "clients.laptop.all_paths",
            "clients.laptop.admin",
        ],
    );
    assert!(!ask(h.path(), &["config", "set", "clients.lap"]).contains(&"clients.laptop".into()));
}

/// The names after `irsync remote SERVER` are the server's, and this machine
/// does not know them.
#[test]
fn no_local_names_after_a_remote_server() {
    let h = home();
    offers(h.path(), &["remote", "nas", "gr"], &["-", "grant"]);
    for words in [
        &["remote", "nas", "export", "remove", ""][..],
        &["remote", "nas", "client", "remove", ""],
        &["remote", "nas", "grant", "add", ""],
        &["remote", "nas", "grant", "add", "photos", "l"],
    ] {
        let got = ask(h.path(), words);
        assert!(
            !got.iter().any(|l| l == "photos" || l == "laptop"),
            "{words:?}: {got:?}"
        );
    }
}

#[test]
fn flags_are_offered_after_a_dash_only() {
    let h = home();
    offers(h.path(), &["--modi"], &["-", "--modify-window"]);
    offers(h.path(), &["pair", ""], &["-"]);
}

#[test]
fn a_flag_that_takes_a_file_offers_files() {
    let h = home();
    for words in [
        &["--config", ""][..],
        &["--identity=/t"],
        &["--exclude-from", ""],
        &["--partial-dir", ""],
        &["index", ""],
        &["export", "add", ""],
    ] {
        offers(h.path(), words, &["files"]);
    }
    offers(h.path(), &["--exclude", ""], &["-"]);
}

#[test]
fn a_fixed_list_of_values_is_offered() {
    let h = home();
    offers(h.path(), &["completions", "f"], &["-", "fish"]);
    offers(
        h.path(),
        &["pair", "--all-exports", "r"],
        &["-", "rw", "ro"],
    );
}

#[test]
fn commands_are_offered_but_not_the_hidden_ones() {
    let h = home();
    offers(h.path(), &["pai"], &["files", "pair"]);
    offers(h.path(), &["ssh"], &["files"]);
    offers(h.path(), &["id", "gen"], &["-"]);
}

#[test]
fn the_config_on_the_line_is_the_one_read() {
    let h = home();
    let other = h.path().join("other.toml");
    irsync_engine::fs::private::write(
        &other,
        format!("config_version = 2\n[servers.elsewhere]\nendpoint_id = \"{ID}\"\n"),
    )
    .unwrap();
    let other = other.to_str().unwrap();
    let want = &["-", "elsewhere"];
    offers(h.path(), &["--config", other, "server", "rm", ""], want);
    let joined = format!("--config={other}");
    offers(h.path(), &["server", "rm", &joined, ""], want);
}

#[test]
fn a_missing_or_broken_config_gives_no_names_and_no_error() {
    let empty = tempfile::tempdir().unwrap();
    let broken = tempfile::tempdir().unwrap();
    config(broken.path(), "[servers\nnonsense");
    for h in [empty.path(), broken.path()] {
        offers(h, &["server", "remove", ""], &["-"]);
        offers(h, &["pai"], &["files", "pair"]);
        offers(h, &["config", "set", "daemon.li"], &["-", "daemon.listen"]);
    }
    assert_eq!(
        std::fs::read_dir(empty.path()).unwrap().count(),
        0,
        "a Tab wrote a file"
    );
}

/// Every other command refuses such a config too.
#[cfg(unix)]
#[test]
fn a_config_open_to_other_users_gives_no_names() {
    let h = home();
    let file = common::bin::locations(h.path()).config.unwrap();
    common::set_mode_where_modes_exist(&file, 0o644).unwrap();
    offers(h.path(), &["server", "remove", ""], &["-"]);
}

/// One match is one line, so such a name would break the answer apart.
#[test]
fn a_name_with_a_line_break_is_left_out() {
    let home = tempfile::tempdir().unwrap();
    config(
        home.path(),
        &format!(
            "[servers.\"a\\nb\"]\nendpoint_id = \"{ID}\"\n[servers.good]\nendpoint_id = \"{ID}\"\n"
        ),
    );
    offers(home.path(), &["server", "remove", ""], &["-", "good"]);
}

/// Anywhere else it is an unknown flag, as it is for an older irsync, which
/// must refuse the scripts' call rather than take its words for a sync.
#[test]
fn only_the_first_argument_asks() {
    let h = home();
    let out = common::irsync_command(h.path())
        .args(["-v", "--tab-complete", "irsync", "my"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}
