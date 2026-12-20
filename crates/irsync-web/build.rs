//! Embeds the page: every file under app/, which tools/build-web-app.sh
//! builds from web/ and which is checked in, so a build needs neither dx
//! nor Node.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn main() {
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let app = root.join("app");
    println!("cargo:rerun-if-changed=app");
    let mut found = Vec::new();
    files(&app, &mut found);
    found.sort();
    let mut code = String::from(
        "/// The page's files: (path, bytes).\npub static FILES: &[(&str, &[u8])] = &[\n",
    );
    for f in &found {
        let rel = f.strip_prefix(&app).expect("under app/");
        let url: Vec<String> = rel
            .components()
            .map(|c| {
                c.as_os_str()
                    .to_str()
                    .expect("a file name in UTF-8")
                    .to_string()
            })
            .collect();
        writeln!(
            code,
            "    ({:?}, include_bytes!({:?})),",
            format!("/{}", url.join("/")),
            f.to_str().expect("a path in UTF-8")
        )
        .unwrap();
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("app_files.rs");
    std::fs::write(out, code).expect("writing app_files.rs");
}
