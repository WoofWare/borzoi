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
//! failing there) nor a refusal of another entry passes for it.

use std::path::Path;

use crate::common::{
    fixture_file, invoke_fcs_dump_census_with_refs, try_invoke_fcs_dump_project_with_refs,
    try_invoke_fcs_dump_with_refs,
};

/// The relative path every case hands fcs-dump.
const RELATIVE: &str = "relative/does_not_exist.dll";

/// An absolute path (on every platform this repository runs on) to place
/// before [`RELATIVE`]. No file is there: each channel checks every entry for
/// absoluteness before it reads any, so only [`RELATIVE`]'s refusal can come
/// back.
const ABSOLUTE: &str = "/borzoi-fcs-dump-refs-absolute/first.dll";

/// The reference lists each channel is given: the relative path alone, and
/// after an absolute one.
fn ref_lists() -> [Vec<&'static Path>; 2] {
    [
        vec![Path::new(RELATIVE)],
        vec![Path::new(ABSOLUTE), Path::new(RELATIVE)],
    ]
}

/// What a batch request's `refs` field answers for [`RELATIVE`].
fn refs_field_refusal() -> String {
    format!("the field refs names {RELATIVE}, which is not an absolute path")
}

#[test]
fn a_relative_ref_in_a_file_batch_request_is_refused() {
    let path = fixture_file("fcs_dump_refs_file", "let x = 1\n");
    for refs in ref_lists() {
        assert_eq!(
            try_invoke_fcs_dump_with_refs("uses", &path, &refs),
            Err(refs_field_refusal()),
            "file-batch request with refs {refs:?}"
        );
    }
}

#[test]
fn a_relative_ref_in_a_project_batch_request_is_refused() {
    let path = fixture_file("fcs_dump_refs_project", "module M\nlet x = 1\n");
    for refs in ref_lists() {
        assert_eq!(
            try_invoke_fcs_dump_project_with_refs(&[&path], &refs),
            Err(refs_field_refusal()),
            "uses-project-batch request with refs {refs:?}"
        );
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
    for refs in ref_lists() {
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
