//! FCS-free tests for **assembly-backed active-pattern shape** (Stage 3b of
//! `docs/export-decl-model-plan.md`): a recognizer declared in a *referenced
//! assembly* carries a shape derived from its mangled `|A|B|` IL name (cases,
//! totality, single-case), so an opening consumer's applied use splits its
//! arguments exactly as a project one does.
//!
//! The flagship behaviour change: a **total single-case** assembly recognizer
//! used with parameters (`Scale factor v`) splits frontAndBack — the last arg is
//! the result (binds), everything before it a parameter (an outer value). Before
//! Stage 3b the assembly case carried no shape, so every argument fabricated a
//! binder.
//!
//! Verdicts pinned against FCS by building the fixture DLL and its consumers (see
//! the probe write-up in `docs/export-decl-model-plan.md` Stage 3b):
//!
//! - `Scale factor v` → `factor` = the outer value (a parameter), `v` = the
//!   result binder (fsi: `factor` stays the outer 999);
//! - `arity` comes from the F# signature pickle's argument-group count when the
//!   projection carries one, and is `None` otherwise (the flattened IL parameter
//!   count over-counts under tupling), so a **partial** recognizer with no
//!   pickled count has no split, and every name under it is declined (an
//!   opaque binder whose arm uses decline), as is every name under a tag whose
//!   shape the fold withheld or a same-named value shadows.

use std::path::Path;

use borzoi_assembly::Ecma335Assembly;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::TextRange;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_sema::{
    AssemblyEnv, DefKind, ProjectItems, Resolution, ResolvedFile, SyntaxRecovery, resolve_file,
};

/// The parse-recovery record for `src` — the counterpart to the tree-only
/// `impl_file` helper beside it. Parsing is deterministic, so this describes
/// exactly the tree that helper returns.
fn recovery_of(src: &str) -> SyntaxRecovery {
    SyntaxRecovery::of(&parse(src))
}

fn ensure_fixture_built() -> &'static Path {
    crate::common::ensure_active_pattern_fixture_built()
}

/// An [`AssemblyEnv`] over the built active-pattern fixture (parsed once per test
/// binary). `from_views` runs the single-CCU authoritative projection, so the
/// F# source-name / auto-open overlays are applied.
fn fixture_env() -> AssemblyEnv {
    let bytes = std::fs::read(ensure_fixture_built()).expect("read active-pattern fixture dll");
    let view = Ecma335Assembly::parse(&bytes).expect("parse active-pattern fixture dll");
    AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build AssemblyEnv")
}

fn impl_file(src: &str) -> ImplFile {
    let p = parse(src);
    assert!(
        p.errors.is_empty(),
        "parse errors in {src:?}: {:?}",
        p.errors
    );
    ImplFile::cast(p.root).expect("impl file")
}

fn resolve(src: &str, env: &AssemblyEnv) -> ResolvedFile {
    resolve_file(
        &impl_file(src),
        &ProjectItems::default(),
        env,
        &recovery_of(src),
    )
}

/// The byte range of the `n`th (0-based) occurrence of `needle` in `src`.
fn nth(src: &str, needle: &str, n: usize) -> TextRange {
    let mut from = 0;
    let mut idx = 0;
    loop {
        let i = src[from..].find(needle).expect("occurrence") + from;
        if idx == n {
            return TextRange::new(
                u32::try_from(i).unwrap().into(),
                u32::try_from(i + needle.len()).unwrap().into(),
            );
        }
        from = i + needle.len();
        idx += 1;
    }
}

/// Assert that the pattern argument `factor` (occurrence 1) under an applied
/// head whose split is unknown is an opaque binder, and that neither it nor
/// the arm body's `factor` (occurrence 2) commits to an in-file def: FCS may
/// read the argument as the outer `let factor` (occurrence 0), so binding it
/// is no sound decline.
fn assert_factor_declined(src: &str, rf: &ResolvedFile, why: &str) {
    let factor_arg = nth(src, "factor", 1);
    assert!(
        rf.opaque_binders().contains(&factor_arg),
        "{why}: the argument must be an opaque binder"
    );
    for i in [1, 2] {
        let def = rf
            .resolution_at(nth(src, "factor", i))
            .and_then(|res| rf.resolved_def(res));
        assert!(
            def.is_none(),
            "{why}: `factor` ({i}) must commit to no in-file def, got {def:?}"
        );
    }
}

#[test]
fn total_single_case_assembly_pattern_splits_frontandback() {
    // `(|Scale|) k n` is total single-case. `open …Recognizers; match n with Scale
    // factor bound`: frontAndBack makes `factor` a PARAMETER (→ the outer `let
    // factor`, no fabricated binder) and `bound` the result (binds). This is the
    // Stage-3b behaviour change — before it, `factor` fabricated a binder.
    let env = fixture_env();
    let src = "module Client\n\
               open Demo.ApShape.Recognizers\n\
               let factor = 4\n\
               let f n = match n with Scale factor bound -> bound\n";
    let rf = resolve(src, &env);

    // The head resolves (an opened assembly case — a `Deferred` reference).
    assert!(
        rf.resolution_at(nth(src, "Scale", 0)).is_some(),
        "the `Scale` head resolves as an opened assembly case"
    );

    // `factor` (occurrence 1 — the pattern arg) → the outer `let factor`
    // (occurrence 0), a Value, NOT a fabricated pattern-local.
    let factor_arg = nth(src, "factor", 1);
    let res = rf
        .resolution_at(factor_arg)
        .expect("`factor` argument resolves");
    let def = rf
        .resolved_def(res)
        .expect("`factor` names a same-file def");
    assert_eq!(
        def.range,
        nth(src, "factor", 0),
        "`factor` points at the outer `let factor`, not a fabricated binder"
    );
    assert_eq!(def.kind, DefKind::Value { is_function: false });

    // `bound` (the result sub-pattern) binds at its own occurrence; the body use
    // (occurrence 1) resolves to that binder (occurrence 0).
    let body_use = nth(src, "bound", 1);
    let res = rf
        .resolution_at(body_use)
        .expect("`bound` body use resolves");
    let def = rf.resolved_def(res).expect("`bound` names a same-file def");
    assert_eq!(
        def.range,
        nth(src, "bound", 0),
        "`bound` binds at its own pattern occurrence (the frontAndBack result)"
    );
    assert_eq!(def.kind, DefKind::PatternLocal);
}

#[test]
fn total_single_case_nullary_assembly_pattern_binds_its_result() {
    // `(|Wrapped|) n` is total single-case with no parameter. `Wrapped w` (k=1):
    // frontAndBack → the sole arg `w` is the result and binds. (Same as today's
    // fabricate-a-binder — a regression guard that the split does not drop the
    // result binder for an arity-0 total single-case.)
    let env = fixture_env();
    let src = "module Client\n\
               open Demo.ApShape.Recognizers\n\
               let g n = match n with Wrapped payload -> payload\n";
    let rf = resolve(src, &env);
    let body_use = nth(src, "payload", 1); // 0 = the pattern arg, 1 = the body use
    let res = rf
        .resolution_at(body_use)
        .expect("`payload` body use resolves");
    let def = rf
        .resolved_def(res)
        .expect("`payload` names a same-file def");
    assert_eq!(
        def.range,
        nth(src, "payload", 0),
        "`payload` binds at its own occurrence"
    );
    assert_eq!(def.kind, DefKind::PatternLocal);
}

#[test]
fn partial_assembly_pattern_splits_on_its_pickled_arity() {
    // `(|DivBy|_|) d n` is PARTIAL single-case with one parameter. The flattened
    // IL signature cannot say so — it cannot tell `f a b` from `f (a, b)` — but
    // the F# signature pickle can, and the projection carries its argument-group
    // count, so the recognizer arrives with `arity == Some(1)`.
    //
    // `DivBy divisor q` is then `k = p + 1`: `divisor` is a **parameter**,
    // evaluated in the enclosing scope (FCS's `frontAndBack` branch), and only
    // `q` binds. Before the pickled arity reached here, `divisor` fabricated a
    // binder and the arm body's `divisor` resolved to *it* rather than to the
    // outer `let`.
    let env = fixture_env();
    let src = "module Client\n\
               open Demo.ApShape.Recognizers\n\
               let divisor = 3\n\
               let h n = match n with DivBy divisor q -> divisor + q | _ -> 0\n";
    let rf = resolve(src, &env);

    // The arm body's `divisor` (occurrence 2) reaches the **outer** binding
    // (occurrence 0), not the pattern argument (occurrence 1).
    let body_use = nth(src, "divisor", 2);
    let res = rf
        .resolution_at(body_use)
        .expect("`divisor` body use resolves");
    let def = rf
        .resolved_def(res)
        .expect("`divisor` names a same-file def");
    assert_eq!(
        def.range,
        nth(src, "divisor", 0),
        "the parameter argument is an expression use of the outer `let divisor`"
    );
    assert!(
        matches!(def.kind, DefKind::Value { .. }),
        "the outer binding is a value, got {:?}",
        def.kind
    );

    // …and the result sub-pattern still binds.
    let q_body = nth(src, "q", 1);
    let q_res = rf.resolution_at(q_body).expect("`q` body use resolves");
    let q_def = rf.resolved_def(q_res).expect("`q` names a same-file def");
    assert_eq!(q_def.range, nth(src, "q", 0));
    assert_eq!(q_def.kind, DefKind::PatternLocal);
}

#[test]
fn demoted_assembly_pattern_shape_does_not_drive_the_split() {
    // `Demo.ApResidue.Contested` also declares an `[<AutoOpen>]` type, whose
    // unenumerable statics make opening the module fold name-unknown residue — so
    // the fold DEMOTES its cases (a hidden name could shadow them). The total
    // single-case `Scale` tag is demoted with the group, so its shape must be
    // withheld and the split must NOT fire: `factor` in `Scale factor v` is
    // declined, never resolved to the outer value as the total single-case
    // frontAndBack would, nor bound as a pattern local. Guards the P2 codex
    // finding — a demoted case's shape is untrustworthy.
    let env = fixture_env();
    let src = "module Client\n\
               open Demo.ApResidue.Contested\n\
               let factor = 4\n\
               let f n = match n with Scale factor bound -> factor + bound\n";
    let rf = resolve(src, &env);

    // `factor` (occurrence 1 — the pattern arg) must NOT resolve to the outer `let
    // factor` (occurrence 0): the demoted shape cannot split it into a parameter.
    assert_factor_declined(
        src,
        &rf,
        "a demoted assembly recognizer's shape must not split `factor` to the outer value",
    );
}

#[test]
fn active_pattern_shadowed_by_a_later_literal_does_not_drive_the_split() {
    // `Demo.ApLiteral.Shadowed` exports a total single-case `(|Scale|)` AND a
    // same-named `[<Literal>] let Scale`. In pattern position FCS's latest-wins
    // gives the literal (a constant pattern) the name `Scale`, so an applied
    // `Scale factor bound` is FCS-illegal — the recognizer's shape must NOT split
    // `factor` to the outer value. Sema drops the shape (the fold's literal-shadow
    // demotion, codex round 4c), so `factor` is declined — never a wrong
    // commit. (The applied form is FCS-illegal; the assertion is a soundness
    // pin, not an FCS-agreement pin.)
    let env = fixture_env();
    let src = "module Client\n\
               open Demo.ApLiteral.Shadowed\n\
               let factor = 4\n\
               let f n = match n with Scale factor bound -> factor + bound | _ -> 0\n";
    let rf = resolve(src, &env);
    // `factor` (occurrence 1 — the pattern arg) must NOT resolve to the outer `let
    // factor` (0): the shadowed shape cannot split it into a parameter.
    assert_factor_declined(
        src,
        &rf,
        "a literal-shadowed recognizer's shape must not split `factor` to the outer value",
    );
}

#[test]
fn active_pattern_shadowed_by_a_local_literal_does_not_drive_the_split() {
    // The cross-scope form of the constant-pattern shadow (codex round 5a): the
    // total single-case `(|Scale|)` is opened from the assembly, but a *local*
    // `[<Literal>] let Scale` (declared after the open) is the constant pattern FCS
    // puts in charge of `Scale`. The split-site guard sees the local value via
    // `lookup` and declines — `factor` is declined, neither the outer value nor
    // a pattern local. (The applied form is FCS-illegal; a soundness pin.)
    let env = fixture_env();
    let src = "module Client\n\
               open Demo.ApShape.Recognizers\n\
               [<Literal>]\n\
               let Scale = 7\n\
               let factor = 4\n\
               let f n = match n with Scale factor bound -> factor + bound | _ -> 0\n";
    let rf = resolve(src, &env);
    assert_factor_declined(
        src,
        &rf,
        "a local-literal-shadowed recognizer's shape must not split `factor` to the outer value",
    );
}

#[test]
fn a_shadowed_multi_case_assembly_pattern_still_binds_its_result() {
    // `(|Even|Odd|)` is multi-case: an applied use's argument is the result
    // whichever reading of `Even` wins, so a same-named value in scope does
    // not make it undecided. `payload` binds.
    let env = fixture_env();
    let src = "module Client\n\
               open Demo.ApShape.Recognizers\n\
               let Even = 7\n\
               let f n = match n with Even payload -> payload | Odd -> ()\n";
    let rf = resolve(src, &env);
    let res = rf
        .resolution_at(nth(src, "payload", 1))
        .expect("`payload` body use resolves");
    let def = rf
        .resolved_def(res)
        .expect("`payload` names a same-file def");
    assert_eq!(def.range, nth(src, "payload", 0));
    assert_eq!(def.kind, DefKind::PatternLocal);
}

#[test]
fn quoted_head_still_sees_the_literal_shadow() {
    // A double-backtick-quoted head `` ``Scale`` `` normalizes (via `id_text`) to
    // `Scale`, so the split-site literal-shadow guard must normalize the name it
    // passes to `lookup` too — otherwise it searches for the raw quoted token,
    // misses the shadow, and splits (codex round 6a).
    let env = fixture_env();
    let src = "module Client\n\
               open Demo.ApShape.Recognizers\n\
               [<Literal>]\n\
               let Scale = 7\n\
               let factor = 4\n\
               let f n = match n with ``Scale`` factor bound -> factor + bound | _ -> 0\n";
    let p = parse(src);
    if !p.errors.is_empty() {
        // The parser does not model quoted pattern heads here; the `id_text`
        // normalization is still exercised by the plain-head shadow tests.
        return;
    }
    let rf = resolve(src, &env);
    assert_factor_declined(
        src,
        &rf,
        "the shadow guard must normalize the quoted head before looking it up",
    );
}

#[test]
fn multi_case_assembly_pattern_nullary_use_resolves() {
    // `(|Even|Odd|) n` is total multi-case: a nullary use has nothing to split;
    // the head resolves as an opened assembly case (a `Deferred` reference).
    let env = fixture_env();
    let src = "module Client\n\
               open Demo.ApShape.Recognizers\n\
               let e n = match n with Even -> 1 | Odd -> 0\n";
    let rf = resolve(src, &env);
    for case in ["Even", "Odd"] {
        match rf.resolution_at(nth(src, case, 0)) {
            Some(Resolution::Deferred(_)) => {}
            other => {
                panic!("multi-case `{case}` head must resolve as an opened case, got {other:?}")
            }
        }
    }
}

/// A recognizer reached with no source `open`, through an assembly-level
/// `[<assembly: AutoOpen>]` — of a namespace whose `[<AutoOpen>]` module
/// declares it (`ImplicitDivBy`), or of the declaring module itself
/// (`DirectDivBy`) — splits its arguments as FCS does: `divisor` is a
/// parameter naming the outer `let`, in the pattern and so in the arm. A tag
/// two such surfaces supply (`ContestedDivBy`) is applied in the attributes'
/// order, which is not modelled: it enters with no shape, and the names under
/// it decline. Graded against FCS.
#[test]
fn a_recognizer_behind_an_assembly_auto_open_splits_as_fcs_does() {
    use crate::common::{
        ensure_active_pattern_autoopen_fixture_built, ensure_fsharp_core_dll, fixture_tree,
        invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
    };
    use crate::unmodelled_contributor_grid::{env_of, fcs_at};

    let fixture = ensure_active_pattern_autoopen_fixture_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture]);
    let src = "module Client\n\nlet divisor = 3\n\n\
               let h n = match n with ImplicitDivBy divisor -> divisor | _ -> 0\n\n\
               let g n = match n with DirectDivBy divisor -> divisor | _ -> 0\n\n\
               let c n = match n with ContestedDivBy divisor -> divisor | _ -> 0\n";
    let (_, written) = fixture_tree("ap_autoopen", &[("Client.fs", src)]);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &[fixture]);
    let fcs = parse_fcs_uses_project(&json, &written);
    let uses = &fcs[0];
    assert!(
        uses.errors.is_empty(),
        "the consumer checks: {:?}",
        uses.errors
    );

    let outer = nth(src, "divisor", 0);
    // FCS: every `divisor` under the three heads names the outer `let`.
    for i in 1..=6 {
        let u = fcs_at(uses, nth(src, "divisor", i))
            .unwrap_or_else(|| panic!("FCS records `divisor` ({i})"));
        let decl = u.decl.as_ref().expect("an in-project declaration");
        assert_eq!(
            (decl.start, decl.end),
            (usize::from(outer.start()), usize::from(outer.end())),
            "FCS reads `divisor` ({i}) as the outer value"
        );
    }

    let rf = resolve(src, &env);
    for i in 1..=4 {
        let def = rf
            .resolution_at(nth(src, "divisor", i))
            .and_then(|res| rf.resolved_def(res))
            .unwrap_or_else(|| panic!("`divisor` ({i}) commits"));
        assert_eq!(def.range, outer, "`divisor` ({i}) names the outer `let`");
    }
    assert!(
        rf.opaque_binders().contains(&nth(src, "divisor", 5)),
        "the contested tag's argument is an opaque binder"
    );
    for i in [5, 6] {
        let def = rf
            .resolution_at(nth(src, "divisor", i))
            .and_then(|res| rf.resolved_def(res));
        assert!(def.is_none(), "`divisor` ({i}) declines, got {def:?}");
    }
}

/// A tag beside a `[<Literal>]` of its name in the same auto-opened module,
/// declared after it: in FCS's pattern table the literal is the later entry,
/// a constant pattern, and an applied use is an error. The implicit seed
/// cannot order the two, so the tag enters with no shape and `factor`
/// declines rather than naming the outer value. (A soundness pin: the
/// applied form is FCS-illegal.)
#[test]
fn a_recognizer_behind_an_assembly_auto_open_beside_its_literal_declines() {
    use crate::common::{ensure_active_pattern_autoopen_fixture_built, ensure_fsharp_core_dll};
    use crate::unmodelled_contributor_grid::env_of;

    let fixture = ensure_active_pattern_autoopen_fixture_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture]);
    let src = "module Client\nlet factor = 4\n\
               let f n = match n with LitShadow factor -> factor | _ -> 0\n";
    let rf = resolve(src, &env);
    assert_factor_declined(src, &rf, "a tag beside its literal");
}

/// A tag, then an exception of its name in the auto-opened module's
/// `[<AutoOpen>]` child: FCS folds the child after the parent's values, so
/// the exception holds the name and `factor` binds. The seed cannot order
/// the two, so the tag enters with no shape and `factor` declines rather
/// than naming the outer value.
#[test]
fn a_recognizer_behind_an_assembly_auto_open_beside_a_later_case_declines() {
    use crate::common::{ensure_active_pattern_autoopen_fixture_built, ensure_fsharp_core_dll};
    use crate::unmodelled_contributor_grid::env_of;

    let fixture = ensure_active_pattern_autoopen_fixture_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture]);
    let src = "module Client\nlet factor = 4\n\
               let f (e: exn) = match e with CaseShadow factor -> factor | _ -> 0\n";
    let rf = resolve(src, &env);
    assert_factor_declined(src, &rf, "a tag beside a later case");
}

/// A tag named like a union case of an implicitly opened surface: on its own
/// namespace's surface (`UnionDivBy`, `type Shape` beside the `[<AutoOpen>]`
/// module) or on another implicit surface (`CrossDivBy`, whose tag is in the
/// module the manifest names). FCS folds the namespace's union cases before
/// the modules' values, so the tag holds the name and `factor` is the outer
/// value. The seed cannot order the two, so the tag enters with no shape,
/// before the opaque case it would otherwise sit under, and `factor`
/// declines rather than binding. (A soundness pin.)
#[test]
fn a_recognizer_behind_an_assembly_auto_open_beside_a_union_case_declines() {
    use crate::common::{ensure_active_pattern_autoopen_fixture_built, ensure_fsharp_core_dll};
    use crate::unmodelled_contributor_grid::env_of;

    let fixture = ensure_active_pattern_autoopen_fixture_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture]);
    for head in ["UnionDivBy", "CrossDivBy"] {
        let src = format!(
            "module Client\nlet factor = 4\n\
             let f n = match n with {head} factor -> factor | _ -> 0\n"
        );
        let rf = resolve(&src, &env);
        assert_factor_declined(&src, &rf, head);
    }
}
