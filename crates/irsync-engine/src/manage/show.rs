//! The report printed by `irsync show`.

use crate::config::clients::Clients;
use crate::config::exports::Exports;
use crate::config::file::Config;
use crate::config::paths::Paths;
use iroh::EndpointId;
use std::fmt::Write;
use std::path::Path;

fn file_line(label: &str, path: &Path) -> String {
    if path.as_os_str().is_empty() {
        return format!("{label}: none (the system names no folder for it)\n");
    }
    let missing = if path.exists() { "" } else { " (missing)" };
    format!("{label}: {}{missing}\n", path.display())
}

/// An entry of an `rw`/`ro` list: a raw id as is, a known client name
/// with its id, anything else flagged as unknown.
fn entry_text(entry: &str, clients: &Clients) -> String {
    if crate::identity::parse_endpoint_id(entry).is_ok() {
        entry.to_string()
    } else if let Some(c) = clients.get(entry) {
        format!("{entry} ({})", c.client_id)
    } else {
        format!("{entry} (unknown client)")
    }
}

/// The `    rw: ...` and `    ro: ...` lines of one grant table, each only
/// when its list is non-empty. The one spelling of a grant line, shared by
/// `show`, `export list` and `grant list`.
pub fn grant_lines(out: &mut String, rw: &[String], ro: &[String], clients: &Clients) {
    for (label, list) in [("rw", rw), ("ro", ro)] {
        if !list.is_empty() {
            let items: Vec<String> = list.iter().map(|e| entry_text(e, clients)).collect();
            let _ = writeln!(out, "    {label}: {}", items.join(", "));
        }
    }
}

/// One block per export: `name: path`, then `    read_only`,
/// `    index_at_start` and `    fsync` when set, then its grant lines.
pub fn export_blocks(exports: &Exports, clients: &Clients) -> String {
    let mut out = String::new();
    for (name, e) in &exports.exports {
        let _ = writeln!(out, "{name}: {}", e.path.display());
        if e.read_only {
            out.push_str("    read_only\n");
        }
        if e.index_at_start {
            out.push_str("    index_at_start\n");
        }
        if e.fsync {
            out.push_str("    fsync\n");
        }
        grant_lines(&mut out, &e.rw, &e.ro, clients);
    }
    out
}

/// The report: the config file, the identities (`client` is the id and
/// the public key line, then the daemon's id), servers and clients (`server_lines` and
/// `client_lines`, what `server list` and `client list` print) and
/// exports, each section under its name. `client` and `daemon` are none
/// when this machine has no such key.
pub fn report(
    paths: &Paths,
    config: &Config,
    server_lines: &[String],
    client_lines: &[String],
    client: Option<(&EndpointId, &str)>,
    daemon: Option<&EndpointId>,
) -> String {
    let clients = &config.clients;
    let exports = &config.exports;
    let mut out = file_line("config", &paths.config);
    match client {
        Some((id, line)) => {
            let _ = writeln!(out, "client identity: {id}\n{line}");
        }
        None => out.push_str("client identity: none (irsync id add makes one)\n"),
    }
    match daemon {
        Some(id) => {
            let _ = writeln!(out, "daemon identity: {id}");
        }
        None => out.push_str("daemon identity: none (irsync id add daemon makes one)\n"),
    }
    for (title, lines) in [("servers:", server_lines), ("clients:", client_lines)] {
        out.push_str(title);
        out.push('\n');
        for line in lines {
            let _ = writeln!(out, "{line}");
        }
    }
    out.push_str("exports:\n");
    out.push_str(&export_blocks(exports, clients));
    out
}
