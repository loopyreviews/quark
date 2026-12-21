//! Embeds the agent skills from the repository's `skills/` directory into the binary.
//!
//! Every file under `skills/<name>/` becomes an entry of `SKILL_FILES` with its path relative
//! to `skills/`. Hidden files and `README.md` at the top level are left out. A missing or empty
//! directory gives an empty table, so the command builds before any skill has been written.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    let root = manifest.join("../../skills");
    println!("cargo:rerun-if-changed={}", root.display());

    let mut files = Vec::new();
    if root.is_dir() {
        collect(&root, &root, &mut files);
    }
    files.sort();

    let mut out = String::from(
        "/// Files of the shipped skills: (path relative to `skills/`, contents).\n\
         pub static SKILL_FILES: &[(&str, &[u8])] = &[\n",
    );
    for (rel, abs) in &files {
        // Each file is its own rerun trigger too, so editing a skill rebuilds the binary.
        println!("cargo:rerun-if-changed={}", abs.display());
        writeln!(
            out,
            "    ({rel:?}, include_bytes!({:?})),",
            abs.display().to_string()
        )
        .expect("write to a String");
    }
    out.push_str("];\n");

    let dest =
        PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("skills.rs");
    std::fs::write(dest, out).expect("write skills.rs into OUT_DIR");
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect(root, &path, files);
        } else if kind.is_file() {
            let rel = path
                .strip_prefix(root)
                .expect("walked from root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect::<Vec<_>>()
                .join("/");
            // Top-level files describe the directory itself; only files inside a skill ship.
            if !rel.contains('/') {
                continue;
            }
            let abs = path.canonicalize().unwrap_or(path);
            files.push((rel, abs));
        }
    }
}
