//! Prototype for #361: one binary that runs as `irsync`, `fileset`,
//! `pbwalk` or `filegen`, picked by the name it was started under (a
//! link to it). Each program's `main` lives in its library, in the module
//! `program`, which its own binary calls too.

#![forbid(unsafe_code)]

use std::process::ExitCode;

/// The program name: the file name argv[0] ends in, without `.exe`.
fn program() -> String {
    let arg0 = std::env::args_os().next().unwrap_or_default();
    let name = std::path::Path::new(&arg0)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.strip_suffix(".exe").unwrap_or(&name).to_string()
}

fn main() -> ExitCode {
    match program().as_str() {
        #[cfg(feature = "fileset")]
        "fileset" => fileset::program::main(),
        #[cfg(feature = "pbwalk")]
        "pbwalk" => return pbwalk::program::main(),
        #[cfg(feature = "filegen")]
        "filegen" => filegen::program::main(),
        _ => irsync::program::main(),
    }
    ExitCode::SUCCESS
}
