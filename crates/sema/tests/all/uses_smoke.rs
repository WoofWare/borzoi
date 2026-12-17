//! End-to-end smoke test for the `uses` oracle harness: the `uses` projection
//! as `invoke_fcs_dump` fetches it, read through `parse_fcs_uses`. Which of
//! fcs-dump's transports carries the request, and whether its child stays up
//! across requests, are the harness's business and not checked here.
//!
//! Proves the harness round-trips a known case before the Stage C name
//! resolver relies on it: for `let x = 1` followed by a bare `x` in an
//! implementation (`.fs`) file, FCS must report exactly two uses of `x` — the
//! defining occurrence at the binder and a non-defining reference — both
//! with declaration range pointing back at the binder, in the checked file.
//! (FCS also reports the implicit module symbol derived from the file name;
//! that is noise for this test, so we filter to the symbol under test.)
//!
//! `parse_fcs_uses` keeps a declaration only where it names the use's own
//! file, whole path compared. The test moves each declaration of `x` to
//! another file in the checked file's directory, and to a file of the same
//! name in another directory, and sees every declaration of `x` dropped and
//! every use, field for field, otherwise unchanged.

use std::path::Path;

use crate::common::{NormalisedUse, fixture_file, invoke_fcs_dump, parse_fcs_uses};

/// The files the raw `uses` records of `name` give for their range and for
/// their declaration range; fails if a record has no declaration.
fn raw_files(json: &str, name: &str) -> Vec<(String, String)> {
    let dump: serde_json::Value = serde_json::from_str(json).expect("fcs-dump uses JSON");
    let file = |range: &serde_json::Value| {
        range["File"]
            .as_str()
            .expect("a range names its file")
            .to_owned()
    };
    dump["Uses"]
        .as_array()
        .expect("a Uses array")
        .iter()
        .filter(|u| u["SymbolName"] == name)
        .map(|u| (file(&u["Range"]), file(&u["DeclRange"])))
        .collect()
}

/// `json` with the declaration file of every record of `name` set to
/// `file`.
fn with_declarations_in(json: &str, name: &str, file: &str) -> String {
    let mut dump: serde_json::Value = serde_json::from_str(json).expect("fcs-dump uses JSON");
    for u in dump["Uses"].as_array_mut().expect("a Uses array") {
        if u["SymbolName"] == name {
            u["DeclRange"]["File"] = serde_json::Value::from(file);
        }
    }
    dump.to_string()
}

/// One use's span, whether it is the defining one, and its in-file
/// declaration.
type Span = (usize, usize, bool, Option<(usize, usize)>);

/// Each use of `x`, sorted, as a [`Span`].
fn x_spans(uses: &[NormalisedUse]) -> Vec<Span> {
    let mut spans: Vec<_> = uses
        .iter()
        .filter(|u| u.name == "x")
        .map(|u| (u.start, u.end, u.is_from_definition, u.decl))
        .collect();
    spans.sort_unstable();
    spans
}

#[test]
fn uses_round_trips_a_let_binding_and_its_reference() {
    let source = "let x = 1\nx\n";
    let path = fixture_file("uses_smoke", source);
    assert_eq!(
        path.extension().and_then(|e| e.to_str()),
        Some("fs"),
        "the fixture is an implementation file, not a script: {path:?}"
    );

    let json = invoke_fcs_dump("uses", &path);

    // Both records of `x` are of the checked file, and so is each one's
    // declaration: `parse_fcs_uses` reads a declaration as in-file by
    // comparing these two names, so a blank or shared name would pass it.
    let checked = path.display().to_string();
    assert_eq!(
        raw_files(&json, "x"),
        vec![(checked.clone(), checked.clone()); 2],
        "range and declaration files of the uses of x"
    );

    let uses = parse_fcs_uses(&json, source);

    // Restrict to the symbol under test; FCS also emits the implicit module.
    let x_uses: Vec<&NormalisedUse> = uses.iter().filter(|u| u.name == "x").collect();

    // Every range (and in-file declaration) must slice back to the name `x`.
    for u in &x_uses {
        assert_eq!(&source[u.start..u.end], "x", "use range slices to its name");
        if let Some((ds, de)) = u.decl {
            assert_eq!(&source[ds..de], "x", "decl range slices to the binder name");
        }
    }

    let defs: Vec<&&NormalisedUse> = x_uses.iter().filter(|u| u.is_from_definition).collect();
    let refs: Vec<&&NormalisedUse> = x_uses.iter().filter(|u| !u.is_from_definition).collect();

    assert_eq!(defs.len(), 1, "exactly one defining use of x: {x_uses:?}");
    assert_eq!(
        refs.len(),
        1,
        "exactly one referencing use of x: {x_uses:?}"
    );

    // The defining use is the binder `x` at byte 4..5; its declaration points
    // at itself.
    let def = defs[0];
    assert_eq!((def.start, def.end), (4, 5));
    assert_eq!(def.decl, Some((4, 5)));

    // The reference is the bare `x` on line 2 at byte 10..11; its declaration
    // points back at the binder.
    let r = refs[0];
    assert_eq!((r.start, r.end), (10, 11));
    assert_eq!(r.decl, Some((4, 5)));

    assert_eq!(
        x_spans(&uses),
        [(4, 5, true, Some((4, 5))), (10, 11, false, Some((4, 5)))]
    );

    // The same answer with each declaration of `x` in another file: every
    // use, of `x` or not, reads back field for field as it did, but that each
    // use of `x` loses its declaration.
    let expected: Vec<NormalisedUse> = uses
        .iter()
        .map(|u| NormalisedUse {
            decl: if u.name == "x" { None } else { u.decl },
            ..u.clone()
        })
        .collect();
    let checked_path = Path::new(&checked);
    let other_name = checked_path.with_file_name("Other.fs");
    let other_dir = Path::new("/borzoi-uses-smoke").join(
        checked_path
            .file_name()
            .expect("the fixture has a file name"),
    );
    for elsewhere in [other_name, other_dir] {
        let elsewhere = elsewhere.display().to_string();
        assert_ne!(elsewhere, checked);
        let moved = parse_fcs_uses(&with_declarations_in(&json, "x", &elsewhere), source);
        assert_eq!(
            x_spans(&moved),
            [(4, 5, true, None), (10, 11, false, None)],
            "declarations of x moved to {elsewhere} are not read as in {checked}"
        );
        assert_eq!(
            moved, expected,
            "moving the declarations of x to {elsewhere} changes nothing else"
        );
    }
}
