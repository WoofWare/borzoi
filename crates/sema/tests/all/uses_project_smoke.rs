//! Stage A smoke test: prove the project-aware FCS oracle harness round-trips a
//! known *cross-file* resolution before any resolver relies on it (the analogue
//! of `uses_smoke.rs` for the single-file harness).
//!
//! No `sema` code is exercised — this is harness-only infrastructure built
//! ahead of its consumer (Stage B, the Compile-order fold). The files use named
//! modules + `open`, which our parser does not fully model yet but FCS resolves
//! fine; the harness is pure FCS, so that is exactly what it must handle.

use crate::common::{
    ensure_type_provider_fixture_built, fixture_file, invoke_fcs_dump_project,
    parse_fcs_uses_project, try_invoke_fcs_dump_project_with_refs,
};

/// A two-file project where `file2` references a `let` declared in `file1`. The
/// harness must report, in `file2`, a non-definition use of that name whose
/// declaration site is the binder back in `file1`.
#[test]
fn cross_file_use_reports_its_declaration_in_the_earlier_file() {
    // file1 declares `foo`; file2 opens file1's module and references `foo`.
    let file1_src = "module Shared\nlet foo = 1\n";
    let file2_src = "module Other\nopen Shared\nlet bar = foo\n";
    let file1 = fixture_file("uses_project_1", file1_src);
    let file2 = fixture_file("uses_project_2", file2_src);

    // Compile order is load-bearing: file1 before file2.
    let json = invoke_fcs_dump_project(&[&file1, &file2]);

    let sources = vec![
        (file1.clone(), file1_src.to_string()),
        (file2.clone(), file2_src.to_string()),
    ];
    let files = parse_fcs_uses_project(&json, &sources);

    // The cross-file fact: in file2, the use of `foo` resolves to its binder in
    // file1.
    let f2 = files
        .iter()
        .find(|f| f.path == file2)
        .expect("uses reported for file2");
    let foo_use = f2
        .uses
        .iter()
        .find(|u| u.name == "foo" && !u.is_from_definition)
        .expect("a non-definition use of `foo` in file2");

    let decl = foo_use
        .decl
        .as_ref()
        .expect("`foo`'s declaration is in-project (file1), not None");
    assert_eq!(decl.file, file1, "the declaration of `foo` is in file1");
    let foo_binder = file1_src.find("foo").expect("foo binder in file1");
    assert_eq!(
        (decl.start, decl.end),
        (foo_binder, foo_binder + "foo".len()),
        "declaration range is `foo`'s binder in file1"
    );

    // And the use itself is the `foo` on file2's `let bar = foo` line.
    let foo_at = file2_src.rfind("foo").expect("foo use in file2");
    assert_eq!(
        (foo_use.start, foo_use.end),
        (foo_at, foo_at + "foo".len()),
        "use range is `foo` in file2"
    );

    // Sanity: file1's own definition of `foo` reports an in-file declaration —
    // proving the same-file case still projects correctly under the project
    // oracle.
    let f1 = files
        .iter()
        .find(|f| f.path == file1)
        .expect("uses reported for file1");
    let foo_def = f1
        .uses
        .iter()
        .find(|u| u.name == "foo" && u.is_from_definition)
        .expect("the defining occurrence of `foo` in file1");
    let def_decl = foo_def.decl.as_ref().expect("definition has a decl site");
    assert_eq!(def_decl.file, file1);
    assert_eq!((def_decl.start, def_decl.end), (foo_binder, foo_binder + 3));
}

/// A project referencing a type provider's runtime assembly is refused. FCS
/// loads the provider's design-time assembly into the oracle's process
/// through the CLR, which never unloads it, so a later request's answer could
/// depend on this one.
#[test]
fn a_type_provider_reference_is_refused() {
    let src = "module UsesProvider\nlet x = SemaTypeProviderFixture.value\n";
    let file = fixture_file("uses_project_type_provider", src);
    let provider = ensure_type_provider_fixture_built();
    let answer = try_invoke_fcs_dump_project_with_refs(&[&file], &[provider]);
    match answer {
        Err(why) if why.contains("type provider") => {}
        other => panic!("a type provider reference must be refused: {other:?}"),
    }
}

/// Two declarations can have both the same basename and the same byte span.
#[test]
fn project_uses_keep_the_directory_of_each_declaration() {
    let (_, sources) = crate::common::fixture_tree(
        "uses_same_name",
        &[
            ("left/Pair.fs", "module Left\nlet x = 1\n"),
            ("right/Pair.fs", "module Rght\nlet x = 2\n"),
            ("Use.fs", "module Use\nlet both = Left.x, Rght.x\n"),
        ],
    );
    let paths: Vec<_> = sources.iter().map(|(p, _)| p.as_path()).collect();
    let files = parse_fcs_uses_project(&invoke_fcs_dump_project(&paths), &sources);
    assert_eq!(
        files.iter().map(|f| f.path.as_path()).collect::<Vec<_>>(),
        paths
    );
    for (i, spelling) in ["Left.x", "Rght.x"].iter().enumerate() {
        let start = sources[2].1.find(spelling).unwrap();
        let u = files[2]
            .uses
            .iter()
            .find(|u| u.start == start && u.end == start + spelling.len())
            .unwrap();
        let decl = u.decl.as_ref().expect("an in-project declaration");
        assert_eq!(decl.file, sources[i].0);
        assert_eq!(&sources[i].1[decl.start..decl.end], "x");
    }
}
