//! What a resolved file **commits**, as one surface.
//!
//! Name resolution records into two range-keyed maps: ordinary occurrences, and
//! attribute types (kept apart because they answer FCS's suffix-first candidate
//! walk). Both are served — the LSP navigates an attribute name through the
//! second exactly as it navigates any other name — so anything asking "what does
//! this file claim here?" has to read both. A consumer that reads only
//! `resolution_at` sees a committed attribute answer as silence, and silence is
//! what a differential treats as *making no claim*: the answer goes uncompared,
//! and a wrong one is invisible.
//!
//! These are the FCS-free cases for that surface. The empirical half rides on
//! `borzoi-corpus-diff`, which grades what the LSP serves from both maps and so
//! diffs real-world attribute uses against FCS.

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_sema::{
    AssemblyEnv, ProjectItems, Resolution, ResolvedFile, SyntaxRecovery, resolve_file,
};

fn resolve(src: &str) -> ResolvedFile {
    let parsed = parse(src);
    assert!(
        parsed.errors.is_empty(),
        "snippet has parse errors: {src:?}: {:?}",
        parsed.errors
    );
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("impl file");
    resolve_file(
        &file,
        &ProjectItems::default(),
        &AssemblyEnv::default(),
        &recovery,
    )
}

/// A file declaring an attribute and using it, so the attribute map is
/// non-empty without needing a referenced assembly: once by its short name,
/// which commits to the declaration, and once by a qualified path, which the
/// resolver records as a deferral.
const ATTRIBUTED: &str = "\
module CommitSurface

type MarkAttribute () =
    inherit System.Attribute ()

[<Mark>]
type Widget =
    { Field : int }

[<CommitSurface.Mark>]
type Gadget =
    { Part : int }
";

/// The range of `needle` in [`ATTRIBUTED`], `skip` bytes into its first
/// occurrence and `len` bytes long: located in the text, not read back from
/// the resolver.
fn at(needle: &str, skip: usize, len: usize) -> TextRange {
    let start = ATTRIBUTED
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} not in the fixture"))
        + skip;
    TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(start + len).unwrap().into(),
    )
}

/// The written attribute name `Mark` in `[<Mark>]`.
fn written_mark() -> TextRange {
    at("[<Mark>]", 2, "Mark".len())
}

/// The written attribute path `CommitSurface.Mark`.
fn written_qualified_mark() -> TextRange {
    at("[<CommitSurface.Mark>]", 2, "CommitSurface.Mark".len())
}

/// The declared names `MarkAttribute` and `Widget`.
fn declarations() -> [TextRange; 2] {
    [
        at("MarkAttribute", 0, "MarkAttribute".len()),
        at("Widget", 0, "Widget".len()),
    ]
}

/// Ranges at which the file names nothing: the attribute brackets, a
/// keyword, a type annotation's colon, the whole file, and, for each written
/// attribute, a range that shares only its start and one that shares only its
/// end.
fn silent_ranges() -> [TextRange; 8] {
    [
        at("[<Mark>]", 2, "Mar".len()),
        at("[<Mark>]", 3, "ark".len()),
        at("[<CommitSurface.Mark>]", 2, "CommitSurface".len()),
        at("[<CommitSurface.Mark>]", 16, "Mark".len()),
        at("[<Mark>]", 0, "[<".len()),
        at("inherit", 0, "inherit".len()),
        at(" : ", 1, 1),
        TextRange::new(0.into(), u32::try_from(ATTRIBUTED.len()).unwrap().into()),
    ]
}

#[test]
fn an_attribute_answer_is_absent_from_the_main_map() {
    let resolved = resolve(ATTRIBUTED);
    let mark = written_mark();
    assert!(
        resolved.attribute_resolutions().contains_key(&mark),
        "the attribute map answers at the written `Mark` ({mark:?}): {:?}",
        resolved.attribute_resolutions()
    );
    // The premise of the whole surface: asking the main map about an attribute
    // range is not a partial answer, it is no answer.
    for range in resolved.attribute_resolutions().keys() {
        assert_eq!(
            resolved.resolution_at(*range),
            None,
            "main map answers at attribute range {range:?}"
        );
    }
}

#[test]
fn the_commit_surface_answers_wherever_either_map_does() {
    let resolved = resolve(ATTRIBUTED);
    for declared in declarations() {
        assert!(
            resolved.resolutions().contains_key(&declared),
            "the main map answers at the declaration {declared:?}"
        );
    }
    assert!(
        resolved
            .attribute_resolutions()
            .contains_key(&written_mark())
    );
    assert!(
        matches!(
            resolved
                .attribute_resolutions()
                .get(&written_qualified_mark()),
            Some(Resolution::Deferred(_))
        ),
        "the attribute map records the qualified path's deferral: {:?}",
        resolved.attribute_resolutions()
    );
    for (range, res) in resolved
        .resolutions()
        .iter()
        .chain(resolved.attribute_resolutions().iter())
    {
        assert_eq!(
            resolved.committed_resolution_at(*range),
            Some(*res),
            "commit surface loses the answer at {range:?}"
        );
    }
}

#[test]
fn the_commit_surface_is_silent_where_both_maps_are() {
    let resolved = resolve(ATTRIBUTED);
    for range in silent_ranges() {
        assert!(
            !resolved.resolutions().contains_key(&range)
                && !resolved.attribute_resolutions().contains_key(&range),
            "the fixture's silent range {range:?} is answered"
        );
        assert_eq!(
            resolved.committed_resolution_at(range),
            None,
            "commit surface answers where neither map does, at {range:?}"
        );
    }
}

#[test]
fn the_two_commit_maps_answer_at_disjoint_ranges() {
    // The union is only unambiguous because the maps do not collide; the
    // resolver debug-asserts this on every file it finishes, and this pins the
    // property for a file that populates both.
    let resolved = resolve(ATTRIBUTED);
    assert!(
        !resolved.resolutions().is_empty() && !resolved.attribute_resolutions().is_empty(),
        "the fixture populates both maps"
    );
    for range in resolved.attribute_resolutions().keys() {
        assert!(
            !resolved.resolutions().contains_key(range),
            "both maps answer at {range:?}"
        );
    }
}
