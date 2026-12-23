//! Direct (FCS-free) tests for **exception-constructor name resolution**: an
//! `exception E of …` definition introduces a constructor `E` in the *value*
//! namespace (and an exception type, a later slice). It is interned as a
//! [`DefKind::ExceptionCase`] binder, its defining occurrence resolves to
//! itself, and a same-file *use* — as a constructor in an expression
//! (`E "x"` / `Bang`) or as a pattern head (`match e with E m -> …`) — resolves
//! to that binder. An exception is never `[<RequireQualifiedAccess>]`, so its
//! constructor is always in unqualified scope.
//!
//! These assert the resolver's output directly (no oracle), pinning exact
//! ranges/kinds; the FCS differential over exception snippets lives in
//! `resolve_diff.rs`. Mirrors the style of `resolve_union_cases.rs`.

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::TextRange;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_sema::{
    AssemblyEnv, DefKind, ProjectItems, Resolution, ResolvedFile, SyntaxRecovery, resolve_file,
};

use crate::common::use_grade::{FcsVerdict, FileBuilder, OurVerdict, Site, grade_project};

/// Parse `src` (asserting it is in the parser subset) and resolve it as a lone
/// single file.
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

/// The byte range of the `n`th (0-based) occurrence of `needle` in `src`.
fn nth(src: &str, needle: &str, n: usize) -> TextRange {
    let mut from = 0;
    for _ in 0..n {
        let i = src[from..].find(needle).expect("occurrence") + from;
        from = i + needle.len();
    }
    let i = src[from..].find(needle).expect("occurrence") + from;
    TextRange::new(
        u32::try_from(i).unwrap().into(),
        u32::try_from(i + needle.len()).unwrap().into(),
    )
}

/// Assert the use of `needle` at occurrence index `use_idx` resolves to the
/// exception-constructor definition at occurrence index `def_idx`, with
/// [`DefKind::ExceptionCase`].
fn assert_exception_use(src: &str, needle: &str, use_idx: usize, def_idx: usize) {
    let rf = resolve(src);
    let use_range = nth(src, needle, use_idx);
    let res = rf
        .resolution_at(use_range)
        .unwrap_or_else(|| panic!("no resolution at {needle:?} use ({use_idx}) in {src:?}"));
    // An exception constructor resolves as a `Local` (anonymous-root file) or an
    // `Item` (a real-root file, where it is exported with one identity for
    // cross-file resolution); either way it names an in-file def.
    assert!(
        matches!(res, Resolution::Local(_) | Resolution::Item(_)),
        "expected an in-file exception resolution for {needle:?} in {src:?}, got {res:?}"
    );
    let def = rf
        .resolved_def(res)
        .expect("the resolution names an in-file def");
    assert_eq!(
        def.range,
        nth(src, needle, def_idx),
        "{needle:?} use ({use_idx}) points at the wrong def in {src:?}"
    );
    assert_eq!(
        def.kind,
        DefKind::ExceptionCase,
        "{needle:?} should be an exception case"
    );
}

#[test]
fn exception_definition_resolves_to_itself() {
    let src = "exception MyErr of string\n";
    let rf = resolve(src);
    let def_range = nth(src, "MyErr", 0);
    let res = rf
        .resolution_at(def_range)
        .expect("exception def occurrence resolves to itself");
    let def = rf.resolved_def(res).expect("names a def");
    assert_eq!(def.range, def_range);
    assert_eq!(def.kind, DefKind::ExceptionCase);
}

#[test]
fn nullary_exception_use_in_expression_resolves() {
    // `let e = Bang` — the `Bang` expression use jumps to the exception def.
    assert_exception_use("exception Bang\nlet e = Bang\n", "Bang", 1, 0);
}

#[test]
fn exception_with_payload_used_as_constructor_resolves() {
    // `let e = MyErr "x"` — `MyErr` (a constructor application) resolves to the
    // exception def.
    assert_exception_use(
        "exception MyErr of string\nlet e = MyErr \"x\"\n",
        "MyErr",
        1,
        0,
    );
}

#[test]
fn nullary_exception_pattern_head_resolves() {
    // `match x with Bang -> …`: the nullary pattern head resolves to the
    // exception def rather than binding a fresh variable.
    let src = "exception Bang\nlet f x = match x with Bang -> 1 | _ -> 0\n";
    assert_exception_use(src, "Bang", 1, 0);
}

#[test]
fn payload_exception_pattern_resolves_head_and_binds_arg() {
    // `match x with MyErr z -> z | _ -> ""` — `MyErr` resolves to the exception;
    // the payload binder `z` is a fresh local and the body `z` resolves to it.
    // The binder is named `z` — a letter that appears nowhere else in the snippet
    // — so the single-char `nth(.., "z", ..)` search is unambiguous (`m` would
    // collide with the `m` in `match`).
    let src = "exception MyErr of string\nlet f x = match x with MyErr z -> z | _ -> \"\"\n";
    assert_exception_use(src, "MyErr", 1, 0);
    let rf = resolve(src);
    let z_use = nth(src, "z", 1);
    let res = rf
        .resolution_at(z_use)
        .expect("payload binder `z` use resolves");
    let def = rf.resolved_def(res).expect("names a def");
    assert_eq!(def.range, nth(src, "z", 0), "`z` use points at its binder");
    assert!(
        !matches!(def.kind, DefKind::ExceptionCase),
        "the payload binder `z` is a local, not an exception case"
    );
}

#[test]
fn abbreviation_introduces_constructor() {
    // `exception Alias = MyErr` introduces a new constructor `Alias` in the value
    // namespace (FCS reports `Alias` as its own in-file symbol); `Alias "x"`
    // resolves to that definition. "Alias": def (0), use (1).
    let src = "exception MyErr of string\nexception Alias = MyErr\nlet e = Alias \"x\"\n";
    assert_exception_use(src, "Alias", 1, 0);
}

#[test]
fn abbreviation_target_resolves_to_original_exception() {
    // The abbreviation *target* `= MyErr` is an in-file exception reference: it
    // resolves to the original exception def (go-to-definition on the target),
    // even though FCS's symbol-use dump does not surface it. "MyErr": def (0),
    // abbreviation target (1).
    let src = "exception MyErr of string\nexception Alias = MyErr\nlet e = Alias \"x\"\n";
    assert_exception_use(src, "MyErr", 1, 0);
}

#[test]
fn abbreviation_target_is_shadowed_by_a_later_value() {
    // An abbreviation target is resolved through the ordinary *value* namespace
    // (latest-wins), NOT a type/exception-only lookup: a later same-named value
    // shadows the exception, so `exception Other = E` resolves its target `E` to
    // the `let E = 0` value (occurrence 1), not the earlier exception. F# then
    // reports FS0921 "Not an exception" — a *type* error, but the *name* still
    // resolves to the value, and FS0921 only fires because a value (not a type)
    // was found. Verified directly against the F# compiler. "E": exception def
    // (0), value def (1), abbreviation target (2).
    let src = "exception E of string\nlet E = 0\nexception Other = E\nlet o = Other\n";
    let rf = resolve(src);
    // A value is no exception, so `Other` is a declining binder, and so is
    // its later use.
    assert!(rf.opaque_binders().contains(&nth(src, "Other", 0)));
    assert!(matches!(
        rf.resolution_at(nth(src, "Other", 1)),
        None | Some(Resolution::Deferred(_))
    ));
    let res = rf
        .resolution_at(nth(src, "E", 2))
        .expect("abbreviation target resolves");
    let def = rf.resolved_def(res).expect("names a def");
    assert_eq!(
        def.range,
        nth(src, "E", 1),
        "target resolves to the shadowing value, not the earlier exception"
    );
    assert!(
        matches!(def.kind, DefKind::Value { .. }),
        "target resolves to the value that shadows the exception"
    );
}

/// An abbreviation of something that is not an exception defines nothing:
/// FCS abandons the definition (`tcNotAnException`, or FS0039 for an unbound
/// target) before recording its binder, so a later `E` is unbound there. Ours
/// must not commit it to the abbreviation's name.
#[test]
fn abbreviation_of_an_unbound_name_defines_nothing() {
    let src = "exception E = Undefined\nlet v = E\n";
    let rf = resolve(src);
    let res = rf.resolution_at(nth(src, "E", 1));
    assert!(
        matches!(res, None | Some(Resolution::Deferred(_))),
        "the later E must not commit, got {res:?}"
    );
    assert!(
        rf.opaque_binders().contains(&nth(src, "E", 0)),
        "the abbreviation's name is a declining binder"
    );
}

/// In a file with no module header a union case is a [`Resolution::Local`]:
/// it is no exception, so an abbreviation of it is a declining binder too.
#[test]
fn abbreviation_of_a_local_union_case_defines_nothing() {
    let src = "type U = | C\nexception Other = C\nlet o = Other\n";
    let rf = resolve(src);
    assert!(matches!(
        rf.resolution_at(nth(src, "C", 1)),
        Some(Resolution::Local(_))
    ));
    assert!(rf.opaque_binders().contains(&nth(src, "Other", 0)));
    let res = rf.resolution_at(nth(src, "Other", 1));
    assert!(
        matches!(res, None | Some(Resolution::Deferred(_))),
        "the later Other must not commit, got {res:?}"
    );
}

#[test]
fn later_value_shadows_exception_in_expression() {
    // `exception MyErr of string` then `let MyErr = 0` — the later *value* shadows
    // the earlier exception constructor for an *expression* use (FCS resolves the
    // use to the value): source order, latest binding wins via `lookup`.
    // "MyErr": exception def (0), value def (1), use (2).
    let src = "exception MyErr of string\nlet MyErr = 0\nlet y = MyErr\n";
    let rf = resolve(src);
    let res = rf
        .resolution_at(nth(src, "MyErr", 2))
        .expect("MyErr use resolves");
    let def = rf.resolved_def(res).expect("names a def");
    assert_eq!(
        def.range,
        nth(src, "MyErr", 1),
        "expression use points at the later value"
    );
    assert!(matches!(def.kind, DefKind::Value { .. }));
}

#[test]
fn pattern_head_resolves_to_exception_despite_shadowing_value() {
    // In *pattern* position an exception constructor is resolved through F#'s
    // constructor namespace, which ordinary values do not enter — so a later value
    // `MyErr` does NOT shadow the exception `MyErr` for a pattern head (FCS
    // resolves it to the exception), even though it *would* in an expression.
    // "MyErr": exception def (0), value def (1), pattern head (2).
    let src = "exception MyErr of string\nlet MyErr = 0\nlet f x = match x with MyErr m -> m | _ -> \"\"\n";
    assert_exception_use(src, "MyErr", 2, 0);
}

#[test]
fn exception_does_not_leak_across_namespace_blocks() {
    // An exception declared directly under `namespace A` is not visible
    // unqualified in a later `namespace B` block — distinct namespaces are
    // separate scopes, so resolving `Bang` in B's module to A's exception would
    // be wrong.
    let src = "namespace A\nexception Bang\nnamespace B\nmodule M =\n    let e = Bang\n";
    let rf = resolve(src);
    let use_res = rf.resolution_at(nth(src, "Bang", 1));
    assert!(
        !matches!(use_res, Some(Resolution::Local(_))),
        "an exception from namespace A must not leak into namespace B, got {use_res:?}"
    );
}

#[test]
fn nested_module_sees_enclosing_namespace_exception() {
    // An exception at `namespace N` level: a nested `module M` sees its
    // constructor `Bang` unqualified (FCS: `N.Bang`). "Bang": def (0), use in M
    // (1).
    let src = "namespace N\nexception Bang\nmodule M =\n    let e = Bang\n";
    assert_exception_use(src, "Bang", 1, 0);
}

/// What an exception abbreviation's target names, one row of
/// [`abbreviation_targets_agree_with_fcs`].
#[derive(Clone, Copy, Debug)]
enum Target {
    /// A name nothing declares.
    Unresolved,
    /// A `let` value.
    Value,
    /// A union case.
    UnionCase,
    /// A record type, which names no value.
    Type,
    /// The bare `global` marker.
    Global,
    /// An exception of the same file: the must-commit control.
    Exception,
    /// An exception of an earlier file, reached through an `open`: the
    /// cross-file must-commit control.
    EarlierException,
    /// A `let` value of an earlier file, reached through an `open`.
    EarlierValue,
    /// A union case of an earlier file, reached through an `open`.
    EarlierUnionCase,
    /// A .NET type, written dotted, which is no F# exception.
    DotNetType,
}

impl Target {
    const ALL: [Target; 10] = [
        Target::Unresolved,
        Target::Value,
        Target::UnionCase,
        Target::Type,
        Target::Global,
        Target::Exception,
        Target::EarlierException,
        Target::EarlierValue,
        Target::EarlierUnionCase,
        Target::DotNetType,
    ];

    /// The declarations before the abbreviation, and the target's text.
    fn setup(self) -> (&'static str, &'static str) {
        match self {
            Target::Unresolved => ("", "Undefined"),
            Target::Value => ("let v = 1\n", "v"),
            Target::UnionCase => ("type U = | Case\n", "Case"),
            Target::Type => ("type R = { X : int }\n", "R"),
            Target::Global => ("", "global"),
            Target::Exception => ("exception Mine of string\n", "Mine"),
            Target::EarlierException => ("", "Theirs"),
            Target::EarlierValue => ("", "theirValue"),
            Target::EarlierUnionCase => ("", "TheirCase"),
            Target::DotNetType => ("", "System.Object"),
        }
    }

    fn commits(self) -> bool {
        matches!(self, Target::Exception | Target::EarlierException)
    }
}

/// `exception E = X` for each kind of target `X`, with an outer `E` in scope
/// from an earlier file, probed by a bare `E`, a pattern `E`, and a bare `E`
/// in a later file that opens the module; and the same abbreviation in a
/// nested module named like the earlier file's root module `Outer`, in a file
/// that does not open it, probed by a qualified `Outer.E`, which FCS reads in
/// the latest module of that name first. FCS defines `E` only when `X` is an
/// exception (`TcExnDefnCore_Phase1G_EstablishRepresentation`); otherwise it
/// reports an error at the target and every later `E` is the outer one or
/// none. Each use is held to certain-implies-exact, the abbreviation's own
/// name must be interned or declined, and the exception rows must commit.
#[test]
fn abbreviation_targets_agree_with_fcs() {
    let mut files: Vec<(String, String)> = vec![(
        "Outer.fs".to_string(),
        "module Outer\nexception E of string\nexception Theirs of string\nlet theirValue = 1\ntype TheirU = | TheirCase\n"
            .to_string(),
    )];
    let mut sites: Vec<Site> = Vec::new();
    let mut binders: Vec<Site> = Vec::new();
    let mut must_commit: Vec<String> = Vec::new();
    for (i, target) in Target::ALL.into_iter().enumerate() {
        let (setup, text) = target.setup();
        let module = format!("M{i}");
        let tag = format!("{target:?}");
        let mut f = FileBuilder::new(files.len());
        f.line(&format!("module {module}"));
        f.line("open Outer");
        f.text.push_str(setup);
        binders.push(f.site_in_next(&format!("exception E = {text}"), "E", format!("{tag} name")));
        f.line(&format!("exception E = {text}"));
        f.probe("let bare = E", "E", format!("{tag} bare"), &mut sites);
        f.line("let pat (x : exn) =");
        f.line("    match x with");
        f.probe("    | E _ -> 1", "E", format!("{tag} pattern"), &mut sites);
        f.line("    | _ -> 0");
        files.push((format!("{module}.fs"), f.text));
        // No `open Outer` here: an earlier file's target is written through
        // its module.
        let written = match target {
            Target::EarlierException | Target::EarlierValue | Target::EarlierUnionCase => {
                format!("Outer.{text}")
            }
            _ => text.to_string(),
        };
        let mut nested = FileBuilder::new(files.len());
        nested.line(&format!("module Q{i}"));
        nested.text.push_str(setup);
        nested.line("module Outer =");
        binders.push(nested.site_in_next(
            &format!("    exception E = {written}"),
            "E",
            format!("{tag} nested name"),
        ));
        nested.line(&format!("    exception E = {written}"));
        nested.probe(
            "let qualified = Outer.E",
            "Outer.E",
            format!("{tag} qualified"),
            &mut sites,
        );
        files.push((format!("Q{i}.fs"), nested.text));
        let mut later = FileBuilder::new(files.len());
        later.line(&format!("module L{i}"));
        later.line("open Outer");
        later.line(&format!("open {module}"));
        later.probe("let opened = E", "E", format!("{tag} opened"), &mut sites);
        files.push((format!("L{i}.fs"), later.text));
        if target.commits() {
            for probe in ["bare", "pattern", "opened"] {
                must_commit.push(format!("{tag} {probe}"));
            }
        }
    }
    let files: Vec<(&str, String)> = files.iter().map(|(n, s)| (n.as_str(), s.clone())).collect();
    let graded = grade_project(
        "exn_abbrev_targets",
        &files,
        &sites,
        &binders,
        &AssemblyEnv::default(),
    );
    let mut failures = Vec::new();
    for g in &graded.sites {
        let wrong = match (&g.ours, &g.fcs) {
            (OurVerdict::Declined, _) => false,
            (OurVerdict::Committed(file, range), FcsVerdict::Resolved(f, r)) => {
                (file, range) != (f, r)
            }
            (OurVerdict::Committed(file, range), FcsVerdict::FreshBinder(f, r)) => {
                (file, range) != (f, r)
            }
            (OurVerdict::Committed(..), _) => true,
        };
        if wrong {
            failures.push(format!("{}: ours {:?}, FCS {:?}", g.label, g.ours, g.fcs));
        }
        if must_commit.contains(&g.label) && !matches!(g.ours, OurVerdict::Committed(..)) {
            failures.push(format!("{}: must commit, FCS {:?}", g.label, g.fcs));
        }
    }
    for b in &graded.binders {
        if b.fcs_binds && !b.walk_interns && !b.walk_opaque {
            failures.push(format!(
                "{}: FCS binds it, the walk neither interns nor declines it",
                b.label
            ));
        }
        if b.walk_interns && !b.fcs_binds {
            failures.push(format!(
                "{}: the walk interns what FCS does not bind",
                b.label
            ));
        }
    }
    failures.extend(graded.completeness_failures.iter().cloned());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A declined exception abbreviation carrying an error-level attribute, at
/// the head of an applied pattern, in its own file and through a later
/// file's `open`. FCS defines `E` and raises at the head on `E`'s own
/// attribute before it checks the arguments, so `x` is never bound; the walk
/// declines `E`, and must leave the arguments undecided rather than intern
/// `x` and commit its use.
#[test]
fn an_attributed_declined_abbreviation_leaves_its_pattern_undecided() {
    let mut sites: Vec<Site> = Vec::new();
    let mut f = FileBuilder::new(0);
    f.line("module M");
    f.line("module Inner =");
    f.line("    exception X of string");
    f.line("[<System.Obsolete(\"no\", true)>]");
    f.line("exception E = Inner.X");
    f.probe(
        "let f (e : exn) = match e with E x -> x | _ -> \"\"",
        "x",
        "own file".to_string(),
        &mut sites,
    );
    let mut later = FileBuilder::new(1);
    later.line("module L");
    later.line("open M");
    later.probe(
        "let g (e : exn) = match e with E y -> y | _ -> \"\"",
        "y",
        "opened".to_string(),
        &mut sites,
    );
    let files = vec![("M.fs", f.text), ("L.fs", later.text)];
    let graded = grade_project(
        "exn_abbrev_attributed_head",
        &files,
        &sites,
        &[],
        &AssemblyEnv::default(),
    );
    let mut failures = Vec::new();
    for g in &graded.sites {
        let wrong = match (&g.ours, &g.fcs) {
            (OurVerdict::Declined, _) => false,
            (OurVerdict::Committed(file, range), FcsVerdict::Resolved(f, r)) => {
                (file, range) != (f, r)
            }
            (OurVerdict::Committed(..), _) => true,
        };
        if wrong {
            failures.push(format!("{}: ours {:?}, FCS {:?}", g.label, g.ours, g.fcs));
        }
    }
    failures.extend(graded.completeness_failures.iter().cloned());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
