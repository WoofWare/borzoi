//! Guard test for the channels this crate's harness uses to make a fixture
//! assembly resolvable to fcs-dump's FCS: the `refs` field of a `file-batch`
//! request (`invoke_fcs_dump_with_refs`) and of a `uses-project-batch`
//! request (`invoke_fcs_dump_project_with_refs`), and the
//! `BORZOI_FCS_EXTRA_REFS` environment variable of a one-shot census child
//! (`invoke_fcs_dump_census_with_refs`).
//!
//! A relative path there does not fail: FCS's script-reference resolution
//! silently treats it as unresolvable and produces no diagnostic, so the
//! symbol simply never resolves — indistinguishable from "FCS legitimately
//! couldn't resolve this". Every caller in this workspace already builds
//! absolute paths (`CARGO_MANIFEST_DIR`-anchored fixtures, or NuGet/dotnet
//! root-anchored resolved DLLs in `corpus-diff`), so this is a regression
//! guard: through each channel, fcs-dump must refuse a relative ref path,
//! naming that path, wherever it sits in the list, rather than silently
//! no-op.
//!
//! Each channel's refusal is pinned word for word, so neither a different
//! failure (an absolute path refused, a relative one carried on to FCS and
//! failing there) nor a refusal of another entry passes for it. The relative
//! path is placed alone, first, between two absolute paths, and last.
//!
//! The batch fields take each path as written, so they are also given a
//! relative path that trimming would make absolute (a blank before `/`), and
//! must refuse it with the blank kept.
//!
//! Each channel is driven through the harness function named above, so a
//! reference list reaches fcs-dump as that function spells it. For the
//! environment variable that is the paths joined by `;`: the other spellings
//! fcs-dump accepts there (newline separators, blanks around a path, which it
//! trims, empty entries) are no caller's in this crate, and this test does
//! not try them.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use borzoi_oracle_harness::panic_silence::silence_panics_here;

use crate::common::{
    fixture_file, invoke_fcs_dump_census_with_refs, invoke_fcs_dump_project_with_refs,
    invoke_fcs_dump_with_refs,
};

/// The relative path every channel is handed.
const RELATIVE: &str = "relative/does_not_exist.dll";

/// A relative path that is absolute once trimmed: the batch fields are handed
/// it as well.
const BLANK_LED: &str = " /borzoi-fcs-dump-refs/blank-led.dll";

/// Absolute paths (on every platform this repository runs on) to place
/// around the relative one. No file is at either: each channel checks every
/// entry for absoluteness before it reads any, so only the relative entry's
/// refusal can come back.
const ABSOLUTE: [&str; 2] = [
    "/borzoi-fcs-dump-refs/before.dll",
    "/borzoi-fcs-dump-refs/after.dll",
];

/// The reference lists a channel is given for the relative path `relative`:
/// alone, first, between two absolute paths, and last.
fn ref_lists(relative: &'static str) -> [Vec<&'static Path>; 4] {
    let [before, after] = ABSOLUTE.map(Path::new);
    let relative = Path::new(relative);
    [
        vec![relative],
        vec![relative, after],
        vec![before, relative, after],
        vec![before, relative],
    ]
}

/// What a batch request's `refs` field answers for `relative`.
fn refs_field_refusal(relative: &str) -> String {
    format!("the field refs names {relative}, which is not an absolute path")
}

/// The message `call` panics with; fails the test if it returns.
fn panic_message<T>(call: impl FnOnce() -> T, what: &str) -> String {
    let result = {
        // The panic is the expected outcome, not a test failure: don't let it
        // print to stderr.
        let _silence = silence_panics_here();
        catch_unwind(AssertUnwindSafe(call))
    };
    let Err(payload) = result else {
        panic!("{what} returned instead of refusing")
    };
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_else(|| panic!("{what} panicked with a payload that is not a string"))
}

#[test]
fn a_relative_ref_in_a_file_batch_request_is_refused() {
    let path = fixture_file("fcs_dump_refs_file", "let x = 1\n");
    for relative in [RELATIVE, BLANK_LED] {
        for refs in ref_lists(relative) {
            let what = format!("file-batch request with refs {refs:?}");
            assert_eq!(
                panic_message(|| invoke_fcs_dump_with_refs("uses", &path, &refs), &what),
                format!(
                    "fcs-dump resident batch (uses) failed: {}",
                    refs_field_refusal(relative)
                ),
                "{what}"
            );
        }
    }
}

#[test]
fn a_relative_ref_in_a_project_batch_request_is_refused() {
    let path = fixture_file("fcs_dump_refs_project", "module M\nlet x = 1\n");
    for relative in [RELATIVE, BLANK_LED] {
        for refs in ref_lists(relative) {
            let what = format!("uses-project-batch request with refs {refs:?}");
            assert_eq!(
                panic_message(|| invoke_fcs_dump_project_with_refs(&[&path], &refs), &what),
                format!(
                    "fcs-dump resident batch (uses-project) failed: {}",
                    refs_field_refusal(relative)
                ),
                "{what}"
            );
        }
    }
}

#[test]
fn a_relative_ref_in_the_census_environment_is_refused() {
    #[derive(serde::Deserialize, Debug, PartialEq)]
    struct Line {
        #[serde(rename = "Ok")]
        ok: bool,
        #[serde(rename = "Error")]
        error: String,
    }
    let path = fixture_file("fcs_dump_refs_census", "let x = 1\n");
    for refs in ref_lists(RELATIVE) {
        let out = invoke_fcs_dump_census_with_refs(std::slice::from_ref(&path), &refs);
        let lines: Vec<Line> = out
            .lines()
            .map(|l| serde_json::from_str(l).expect("a census line"))
            .collect();
        assert_eq!(
            lines,
            [Line {
                ok: false,
                error: format!(
                    "BORZOI_FCS_EXTRA_REFS: expected an absolute .dll path, got relative path {RELATIVE}"
                ),
            }],
            "census of one file with BORZOI_FCS_EXTRA_REFS {refs:?}"
        );
    }
}
