//! End-to-end smoke test for the `uses` oracle harness: one request for the
//! `uses` projection of fcs-dump's `file-batch` op, which `invoke_fcs_dump`
//! drives, read through `parse_fcs_uses`. (fcs-dump's one-shot `uses` command
//! is not this harness, and this test does not run it; nor does it check
//! that the pool's child stays up across requests.)
//!
//! Proves the harness round-trips a known case before the Stage C name
//! resolver relies on it: for `let x = 1` followed by a bare `x` in an
//! implementation (`.fs`) file, FCS must report exactly two uses of `x` — the
//! defining occurrence at the binder and a non-defining reference — both
//! with declaration range pointing back at the binder, in the checked file.
//! (FCS also reports the implicit module symbol derived from the file name;
//! that is noise for this test, so we filter to the symbol under test.)
//! `parse_fcs_uses` keeps a declaration only where it names the use's own
//! file, and the test moves each declaration to another file to see it
//! dropped.

use crate::common::{NormalisedUse, fixture_file, invoke_fcs_dump, parse_fcs_uses};

/// The files the raw `uses` records of `name` give for their range and for
/// their declaration range.
fn raw_files(json: &str, name: &str) -> Vec<(String, Option<String>)> {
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
        .map(|u| {
            let decl = &u["DeclRange"];
            (file(&u["Range"]), (!decl.is_null()).then(|| file(decl)))
        })
        .collect()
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
        vec![(checked.clone(), Some(checked.clone())); 2],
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

    // The same answer with each declaration of `x` moved to another file:
    // every use of `x` keeps its range and loses its declaration.
    let mut moved: serde_json::Value = serde_json::from_str(&json).expect("fcs-dump uses JSON");
    for u in moved["Uses"].as_array_mut().expect("a Uses array") {
        if u["SymbolName"] == "x" {
            u["DeclRange"]["File"] = serde_json::Value::from("/borzoi-uses-smoke/Other.fs");
        }
    }
    let moved = parse_fcs_uses(&moved.to_string(), source);
    let spans = |uses: &[NormalisedUse]| -> Vec<(usize, usize, Option<(usize, usize)>)> {
        uses.iter()
            .filter(|u| u.name == "x")
            .map(|u| (u.start, u.end, u.decl))
            .collect()
    };
    let mut kept = spans(&uses);
    kept.sort_unstable();
    let mut dropped = spans(&moved);
    dropped.sort_unstable();
    assert_eq!(kept, [(4, 5, Some((4, 5))), (10, 11, Some((4, 5)))]);
    assert_eq!(
        dropped,
        [(4, 5, None), (10, 11, None)],
        "a declaration in another file is not read as in the checked one"
    );
}
