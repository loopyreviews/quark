//! Embeds the built dashboard (`web/dist`, the documentation site in `web/dist/docs` with it)
//! into the binary.
//!
//! The build must work when the dashboard has not been built, so this writes a list of
//! `include_bytes!` entries for whatever is in `web/dist` (possibly nothing) instead of using a
//! macro that fails on a missing folder. `QUARK_WEB_DIST` points at another folder.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=QUARK_WEB_DIST");

    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let web = manifest.join("../../web");
    let dist = std::env::var_os("QUARK_WEB_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|| web.join("dist"));

    // Watch the dist folder when it exists. When it does not, watch the web folder so that a build
    // appearing there is noticed; a path that does not exist at all would make Cargo rerun this
    // script, and rebuild the server, on every build.
    if dist.is_dir() {
        println!("cargo:rerun-if-changed={}", dist.display());
    } else if web.is_dir() {
        println!("cargo:rerun-if-changed={}", web.display());
    }

    let mut files = Vec::new();
    if dist.is_dir() {
        collect(&dist, &dist, &mut files);
    }
    files.sort();
    let built = files.iter().any(|(rel, _)| rel == "index.html");

    let mut out = String::new();
    let _ = writeln!(
        out,
        "/// Whether `web/dist` held a dashboard build when the server was built."
    );
    let _ = writeln!(out, "pub const BUILT: bool = {built};");
    let _ = writeln!(
        out,
        "/// Every file of the build: its path relative to `dist`, and its bytes."
    );
    let _ = writeln!(out, "pub static FILES: &[(&str, &[u8])] = &[");
    if built {
        for (rel, abs) in &files {
            let _ = writeln!(
                out,
                "    ({rel:?}, include_bytes!({:?})),",
                abs.display().to_string()
            );
        }
    }
    let _ = writeln!(out, "];");

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default());
    if let Err(e) = std::fs::write(out_dir.join("dashboard.rs"), out) {
        panic!("cannot write the dashboard's file list: {e}");
    }
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(root, &path, files);
        } else if let Ok(rel) = path.strip_prefix(root) {
            let rel = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let abs = path.canonicalize().unwrap_or(path);
            files.push((rel, abs));
        }
    }
}
