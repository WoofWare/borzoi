//! This crate's instruction-count examples (`parse_counts`, `sema_counts`,
//! `phase_timings`) must build as the server does. A crate's dev-dependency
//! features reach its examples, so no dev-dependency of this crate may turn
//! on the walk audit's tracing: `borzoi-cst`'s `accessor-trace`, or this
//! crate's own `walk-audit`. borzoi-corpus-diff's tests turn both on instead.

/// The features named in `Cargo.toml`'s `[dev-dependencies]` table, which
/// lists one dependency per line.
fn dev_dependency_lines() -> Vec<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let manifest = std::fs::read_to_string(&path).expect("read Cargo.toml");
    let mut in_dev = false;
    let mut lines = Vec::new();
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_dev = line == "[dev-dependencies]";
            continue;
        }
        if in_dev && !line.starts_with('#') && !line.is_empty() {
            lines.push(line.to_string());
        }
    }
    assert!(
        !lines.is_empty(),
        "Cargo.toml has a [dev-dependencies] table"
    );
    lines
}

#[test]
fn no_dev_dependency_turns_on_the_walk_audit_s_tracing() {
    let offending: Vec<String> = dev_dependency_lines()
        .into_iter()
        .filter(|l| l.contains("accessor-trace") || l.contains("walk-audit"))
        .collect();
    assert_eq!(
        offending,
        Vec::<String>::new(),
        "dev-dependencies that turn on audit tracing"
    );
}
