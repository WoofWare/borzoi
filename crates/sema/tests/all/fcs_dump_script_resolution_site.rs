//! Each oracle resolves a script's options in exactly one place.
//!
//! `fcs-dump` and `fcs-dump-legacy` reach FCS's script resolution
//! (`GetProjectOptionsFromScript`, which picks the script's .NET SDK) only
//! through one function each: `scriptResolutionAsReported` in `fcs-dump`
//! and `scriptOptions` in `fcs-dump-legacy`. In `fcs-dump`,
//! `scriptOptions` wraps that function with the rule about which
//! resolutions the oracle may answer from (FS3384), and only
//! `script-options-batch`, whose answer is the resolution itself, may read
//! the unwrapped one. This check holds each oracle's source to one mention
//! of the method outside comments and strings, so a mode that calls FCS
//! directly fails here instead of escaping the rule unseen. A mode that
//! calls `scriptResolutionAsReported` is not caught here;
//! `fcs_dump_unresolved_sdk` asks every mode with a failing `dotnet`.

use std::path::{Path, PathBuf};

use borzoi_cst::lexer::{Token, lex};

/// FCS's script resolution, as F# code names it.
const RESOLUTION: &str = "GetProjectOptionsFromScript";

const ORACLES: &[&str] = &[
    "tools/fcs-dump/Program.fs",
    "tools/fcs-dump-legacy/Program.fs",
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root")
}

/// The byte offsets of every identifier token in `source` spelt `name`, plain
/// or in double backticks. Comments and string literals lex as their own
/// tokens, so a mention in one is not counted.
fn identifier_offsets(source: &str, name: &str) -> Vec<usize> {
    lex(source)
        .filter_map(|(token, span)| match token {
            Ok(Token::Ident(text) | Token::QuotedIdent(text))
                if text.trim_start_matches("``").trim_end_matches("``") == name =>
            {
                Some(span.start)
            }
            Ok(_) => None,
            Err(e) => panic!(
                "the oracle source does not lex at byte {}: {e:?}",
                span.start
            ),
        })
        .collect()
}

#[test]
fn each_oracle_resolves_scripts_at_one_site() {
    let root = repo_root();
    let mut failures = Vec::new();
    for oracle in ORACLES {
        let source = std::fs::read_to_string(root.join(oracle))
            .unwrap_or_else(|e| panic!("read {oracle}: {e}"));
        let lines: Vec<usize> = identifier_offsets(&source, RESOLUTION)
            .into_iter()
            .map(|at| source[..at].matches('\n').count() + 1)
            .collect();
        if lines.len() != 1 {
            failures.push(format!(
                "{oracle} names {RESOLUTION} at {} sites (lines {lines:?}); \
                 resolve every script through its one resolution site",
                lines.len()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The count above sees a site only if the lexer reports it: three spellings
/// of a call, and the two that are not one.
#[test]
fn the_count_sees_a_call_and_nothing_else() {
    let cases: &[(&str, usize)] = &[
        ("checker.GetProjectOptionsFromScript(p, s)", 1),
        ("checker.GetProjectOptionsFromScript (p, s)", 1),
        ("checker.``GetProjectOptionsFromScript``(p, s)", 1),
        ("// checker.GetProjectOptionsFromScript(p, s)\n()", 0),
        ("let s = \"GetProjectOptionsFromScript\"", 0),
    ];
    for (source, expected) in cases {
        assert_eq!(
            identifier_offsets(source, RESOLUTION).len(),
            *expected,
            "{source:?}"
        );
    }
}
