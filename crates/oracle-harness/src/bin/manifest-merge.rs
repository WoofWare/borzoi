//! Merge a manifest by key when Git merges two branches.
//!
//! Git runs `tools/manifest-merge.sh` with `%O %A %B %P`. The wrapper calls
//! `manifest-merge BASE OURS THEIRS [PATH]`. The first three arguments name
//! files. `PATH` identifies the manifest in diagnostics.
//!
//! For example, if one branch changed the result for `A.fs` and the other
//! changed `B.fs`, [`borzoi_oracle_harness::manifest::merge_files`] keeps
//! both edits. If both changed `A.fs` in different ways, Git needs your
//! help to resolve that entry.
//!
//! * Exit 0 writes the merged file to `OURS`.
//! * Exit 1 writes conflict markers around the disputed entries or header
//!   in `OURS`.
//! * Exit 2 leaves `OURS` unchanged if any input is malformed or lacks
//!   explicit keys. Git also reports this as a conflict.
//!
//! See `docs/continuous-measurements.md` for setup.

use std::process::ExitCode;

use borzoi_oracle_harness::manifest::{MergeFailure, merge_files};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [base, ours, theirs, rest @ ..] = args.as_slice() else {
        eprintln!("usage: manifest-merge BASE OURS THEIRS [PATH]");
        return ExitCode::from(2);
    };
    let path = rest.first().map_or(ours.as_str(), String::as_str);
    let read = |p: &str| {
        std::fs::read_to_string(p).unwrap_or_else(|e| panic!("manifest-merge: read {p}: {e}"))
    };
    match merge_files(&read(base), &read(ours), &read(theirs)) {
        Ok(merged) => {
            write(ours, &merged);
            ExitCode::SUCCESS
        }
        Err(MergeFailure::Conflicts {
            header,
            keys,
            marked,
        }) => {
            write(ours, &marked);
            eprintln!(
                "manifest-merge: {path}: resolve the marked conflicts or regenerate the manifest. \
                 Conflicting keys: {}.{}",
                keys.len(),
                if header {
                    " The header has a conflict."
                } else {
                    ""
                }
            );
            for c in &keys {
                eprintln!("  {}", c.key);
            }
            ExitCode::from(1)
        }
        Err(MergeFailure::Unkeyed { side, entry }) => {
            eprintln!(
                "manifest-merge: {path}: the {side:?} file contains an entry without a tab \
                 between its key and value ({entry:?}). Regenerate the manifest to merge it."
            );
            ExitCode::from(2)
        }
        Err(MergeFailure::Malformed { side, line, error }) => {
            eprintln!("manifest-merge: {path}: could not merge {side:?} (line {line}: {error})");
            ExitCode::from(2)
        }
    }
}

fn write(path: &str, text: &str) {
    std::fs::write(path, text).unwrap_or_else(|e| panic!("manifest-merge: write {path}: {e}"));
}
