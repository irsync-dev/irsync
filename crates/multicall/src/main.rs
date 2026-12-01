//! Prototype for #361: one binary that runs as `irsync`, `fileset`,
//! `pbwalk` or `filegen`, picked by the name it was started under (a
//! link to it). Each program's own `main.rs` is compiled in unchanged, so
//! this measures the size of sharing the standard library and the common
//! dependencies, nothing else.

#[allow(dead_code)]
#[path = "../../irsync/src/main.rs"]
mod irsync_main;

#[cfg(feature = "fileset")]
#[allow(dead_code)]
#[path = "../../fileset/src/main.rs"]
mod fileset_main;

#[cfg(feature = "pbwalk")]
#[allow(dead_code)]
#[path = "../../pbwalk/src/main.rs"]
mod pbwalk_main;

#[cfg(feature = "filegen")]
#[allow(dead_code)]
#[path = "../../filegen/src/main.rs"]
mod filegen_main;

/// The program name: the file name argv[0] ends in, without `.exe`.
fn program() -> String {
    let arg0 = std::env::args_os().next().unwrap_or_default();
    let name = std::path::Path::new(&arg0)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.strip_suffix(".exe").unwrap_or(&name).to_string()
}

fn main() {
    match program().as_str() {
        #[cfg(feature = "fileset")]
        "fileset" => fileset_main::main(),
        #[cfg(feature = "pbwalk")]
        "pbwalk" => std::process::exit(match pbwalk_main::main() {
            c if c == std::process::ExitCode::SUCCESS => 0,
            _ => 1,
        }),
        #[cfg(feature = "filegen")]
        "filegen" => filegen_main::main(),
        _ => irsync_main::main(),
    }
}
