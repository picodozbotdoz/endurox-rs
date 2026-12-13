// Generates Rust constants for the test field table. Runs a stock `mkfldhdr`
// (default C mode — `-m4` language modes only cover C/Go/Java/Python) and
// post-processes the emitted C header into a plain Rust constant file.
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let fd = manifest_dir.join("../ubftab/test.fd");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let mkfldhdr = find_mkfldhdr(&manifest_dir);

    println!("cargo:rerun-if-changed={}", fd.display());
    println!("cargo:rerun-if-env-changed=ENDUROX_MKFLDHDR");

    let status = Command::new(&mkfldhdr)
        .arg("-d")
        .arg(&out)
        .arg(&fd)
        .status()
        .unwrap_or_else(|e| panic!("failed to execute {}: {e}", mkfldhdr.display()));

    if !status.success() {
        panic!(
            "{} failed to generate field constants from {}",
            mkfldhdr.display(),
            fd.display()
        );
    }

    // C mode writes `#define NAME ((BFLDID32)VALUE)` next to the table's
    // basename: test.fd becomes test.fd.h.
    let header = out.join("test.fd.h");
    let c_source = std::fs::read_to_string(&header)
        .unwrap_or_else(|e| panic!("failed to read generated {}: {e}", header.display()));

    let mut rust = String::new();
    for line in c_source.lines() {
        let Some(rest) = line.strip_prefix("#define") else {
            continue;
        };
        let mut fields = rest.split_whitespace();
        let Some(name) = fields.next() else {
            continue;
        };
        let Some(token) = fields.next() else {
            continue;
        };
        // The value token is `((BFLDID32)1667894853)`; other mkfldhdr
        // versions may emit the bare decimal. The field id is always the
        // trailing digit run: strip any trailing cast parentheses, then take
        // the digits after the last non-digit. Scanning from the first
        // digit would stop inside the `BFLDID32` type name and yield the
        // constant `32` for every field.
        let trimmed = token.trim_end_matches(')');
        let start = trimmed
            .rfind(|c: char| !c.is_ascii_digit())
            .map_or(0, |pos| pos + 1);
        let digits: String = trimmed[start..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if digits.is_empty() {
            continue;
        }
        rust.push_str(&format!("pub const {name}: i32 = {digits};\n"));
    }

    let generated = out.join("test.rs");
    std::fs::write(&generated, rust)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", generated.display()));
}

/// Lookup order: `ENDUROX_MKFLDHDR`, the Enduro/X checkout beside the
/// endurox-rs repository, then `PATH`.
fn find_mkfldhdr(manifest_dir: &Path) -> PathBuf {
    if let Ok(path) = env::var("ENDUROX_MKFLDHDR") {
        return PathBuf::from(path);
    }

    // tests/ubf_fields -> tests -> endurox-rs -> parent holding ../endurox.
    let sibling = manifest_dir
        .ancestors()
        .nth(3)
        .map(|parent| parent.join("endurox/mkfldhdr/mkfldhdr"));
    if let Some(path) = sibling {
        if path.exists() {
            return PathBuf::from(path);
        }
    }

    PathBuf::from("mkfldhdr")
}
