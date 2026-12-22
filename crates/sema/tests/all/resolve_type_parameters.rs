//! Direct (FCS-free) tests for **type-parameter** binding: a generic
//! parameter declared by a `type` / `let` / `member` header (`<'T>`) is
//! interned as a binder, its declaring occurrence resolves to itself, and a
//! same-scope `'T` *use* in a type position (or a `'T.Member` expression)
//! resolves to that binder.
//!
//! These assert the resolver's own output directly (no oracle), so they run
//! fast and pin the exact ranges. The FCS differential over generic snippets
//! lives in `resolve_diff.rs` (the strict corpus); the whole-corpus coverage
//! ratchet is `resolve_corpus_diff.rs`.
//!
//! Type parameters live in F#'s *type* namespace, disjoint from values, and are
//! **definition-scoped** (a member's `<'T>` is visible only inside that member),
//! so the resolver models them as a stack of typar frames separate from both the
//! value scope stack and the container-keyed `type_defs` map.

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::TextRange;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_sema::{
    AssemblyEnv, ProjectItems, Resolution, ResolvedFile, SyntaxRecovery, resolve_file,
};

fn resolve(src: &str) -> ResolvedFile {
    let parsed = parse(src);
    assert!(
        parsed.errors.is_empty(),
        "snippet has parse errors (out of subset?): {src:?}: {:?}",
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
    let mut found = None;
    for _ in 0..=n {
        let i = src[from..].find(needle).expect("occurrence") + from;
        found = Some(i);
        from = i + needle.len();
    }
    let i = found.unwrap();
    TextRange::new(
        u32::try_from(i).unwrap().into(),
        u32::try_from(i + needle.len()).unwrap().into(),
    )
}

/// Assert the `use_idx`-th occurrence of `needle` resolves to a local binder
/// whose range is the `decl_idx`-th occurrence of `needle` (its declaration).
/// `needle` is the whole typar including the sigil (`"'T"`), matching FCS's
/// apostrophe-inclusive range.
fn assert_typar_use(src: &str, needle: &str, use_idx: usize, decl_idx: usize) {
    let rf = resolve(src);
    let use_range = nth(src, needle, use_idx);
    let res = rf
        .resolution_at(use_range)
        .unwrap_or_else(|| panic!("no resolution at {needle:?} use #{use_idx} in {src:?}"));
    assert!(
        matches!(res, Resolution::Local(_)),
        "expected a Local typar resolution for {needle:?} use #{use_idx} in {src:?}, got {res:?}"
    );
    let def = rf
        .resolved_def(res)
        .expect("a Local resolution names an in-file def");
    assert_eq!(
        def.range,
        nth(src, needle, decl_idx),
        "{needle:?} use #{use_idx} points at the wrong decl in {src:?}"
    );
}

/// Assert we record *nothing* at the `use_idx`-th occurrence of `needle` — the
/// sound-deferral boundary (a typar with no explicit declaration in scope).
fn assert_typar_unrecorded(src: &str, needle: &str, use_idx: usize) {
    let rf = resolve(src);
    let use_range = nth(src, needle, use_idx);
    let res = rf.resolution_at(use_range);
    assert!(
        !matches!(res, Some(Resolution::Local(_)) | Some(Resolution::Item(_))),
        "expected no in-file binder for {needle:?} use #{use_idx} in {src:?}, got {res:?}"
    );
}

// ---- let / function headers -------------------------------------------------

#[test]
fn let_typar_annotation_use_resolves_to_decl() {
    // `<'T>` is decl #0; the annotation `(x: 'T)` is use #1.
    assert_typar_use("let f<'T> (x: 'T) = x\n", "'T", 1, 0);
}

#[test]
fn let_typar_decl_occurrence_self_resolves() {
    // FCS reports the `<'T>` decl occurrence itself as a resolvable use
    // (IsFromDefinition=False) pointing at itself.
    assert_typar_use("let f<'T> (x: 'T) = x\n", "'T", 0, 0);
}

#[test]
fn let_typar_return_annotation_resolves() {
    // return-type annotation position: `<'T>` #0, `: 'T =` use #1.
    assert_typar_use("let f<'T> (x: 'T) : 'T = x\n", "'T", 2, 0);
}

// ---- type-definition headers ------------------------------------------------

#[test]
fn abbrev_rhs_typar_resolves_to_type_header() {
    // `type Foo<'T> = 'T -> 'T`: decl #0, both RHS uses (#1, #2) resolve to it.
    assert_typar_use("type Foo<'T> = 'T -> 'T\n", "'T", 1, 0);
    assert_typar_use("type Foo<'T> = 'T -> 'T\n", "'T", 2, 0);
}

#[test]
fn record_field_typar_resolves_to_type_header() {
    let src = "type Box<'T> = { Value: 'T }\n";
    assert_typar_use(src, "'T", 1, 0);
}

#[test]
fn union_case_field_typar_resolves_to_type_header() {
    let src = "type Opt<'T> = Nothing | Just of 'T\n";
    assert_typar_use(src, "'T", 1, 0);
}

// ---- member bodies & signatures ---------------------------------------------

#[test]
fn member_sees_enclosing_type_typar() {
    // The type header's `<'T>` is visible in a member signature.
    let src = "type C<'T>() =\n    member _.M(x: 'T) = x\n";
    assert_typar_use(src, "'T", 1, 0);
}

#[test]
fn member_own_typar_resolves_to_member_header() {
    // A member declares its own `<'T>`; the sig use resolves to the member decl.
    let src = "type C() =\n    member _.M<'T>(x: 'T) = x\n";
    assert_typar_use(src, "'T", 1, 0);
}

#[test]
fn member_typar_colliding_with_type_typar_defers() {
    // Both the type and the member declare `'T`. FCS binds the annotation use to
    // the *enclosing type*'s `'T` (verified against the oracle) — the member
    // re-declaration does not win. That is the opposite of the nested-`let` case
    // below, so the shadow rule is context-dependent; rather than model it we
    // defer the colliding use (sound — never a wrong binder). Each *declaration*
    // still self-resolves. Occurrences: #0 type header, #1 member header, #2 use.
    let src = "type C<'T>() =\n    member _.M<'T>(x: 'T) = x\n";
    assert_typar_use(src, "'T", 0, 0); // type-header decl self-resolves
    assert_typar_use(src, "'T", 1, 1); // member-header decl self-resolves
    assert_typar_unrecorded(src, "'T", 2); // colliding annotation use defers
}

// ---- nested generic `let` (local-let typar frames) --------------------------

#[test]
fn local_let_typar_resolves() {
    // A block-level generic `let` pushes its own typar frame: the annotation `'T`
    // resolves to the local header's decl. Occurrences: #0 header, #1 annotation.
    let src = "let outer () =\n    let g<'T> (x: 'T) = x\n    g\n";
    assert_typar_use(src, "'T", 1, 0);
}

#[test]
fn nested_generic_let_distinct_typar_resolves() {
    // Distinct names nest cleanly: the inner `'U` resolves to the inner header
    // (a single declaring frame) and does not leak to the outer `'T`.
    let src = "let outer<'T> () =\n    let inner<'U> (y: 'U) = y\n    inner\n";
    assert_typar_use(src, "'U", 1, 0);
}

#[test]
fn nested_generic_let_colliding_typar_defers() {
    // `let inner<'T>` inside `let outer<'T>`: both declare `'T`. FCS binds the
    // inner annotation to the *inner* `'T` (opposite of the member/type case), so
    // we defer the collision. The inner decl still self-resolves; without the
    // local-`let` frame the outer `'T` would silently (and wrongly) bind the use.
    // Occurrences: #0 outer header, #1 inner header, #2 inner-sig use.
    let src = "let outer<'T> () =\n    let inner<'T> (y: 'T) = y\n    inner\n";
    assert_typar_use(src, "'T", 1, 1); // inner-header decl self-resolves
    assert_typar_unrecorded(src, "'T", 2); // colliding inner use defers
}

// ---- `when` clauses inside an explicit list ----------------------------------

#[test]
fn module_let_constraint_subject_resolves_to_its_list() {
    // FCS declares every `'k` at the first. Occurrences: #0 list, #1 subject,
    // #2 annotation.
    let src = "let f<'k when 'k : comparison> (x: 'k) = x\n";
    assert_typar_use(src, "'k", 1, 0);
    assert_typar_use(src, "'k", 2, 0);
}

#[test]
fn local_let_constraint_subject_resolves_to_its_list() {
    let src = "let outer () =\n    let f<'k when 'k : equality> (x: 'k) = x\n    ()\n";
    assert_typar_use(src, "'k", 1, 0);
}

#[test]
fn member_constraint_subject_resolves_to_its_list() {
    let src = "type C() =\n    member _.M<'k when 'k : null> (x: 'k) = x\n";
    assert_typar_use(src, "'k", 1, 0);
}

#[test]
fn type_constraint_subject_and_named_parameter_resolve_to_its_list() {
    // `'z :> seq<'k>`: the subject is `'z` (#0 of `'z` its declaration), and
    // the `'k` the constraint names is #1 of `'k`.
    let src = "type T<'k, 'z when 'z :> seq<'k>> =\n    { F: 'z }\n";
    assert_typar_use(src, "'z", 1, 0);
    assert_typar_use(src, "'k", 1, 0);
}

#[test]
fn renamed_augmentation_constraint_subject_resolves_to_the_header() {
    // FCS checks an augmentation's clause against the header's own
    // parameters: `'b` (#1) resolves to the augmentation's `<'b …>` (#0).
    let src = "type T<'a when 'a : comparison> =\n    { F: 'a }\n\
               type T<'b when 'b : comparison> with\n    member x.G = x.F\n";
    assert_typar_use(src, "'b", 1, 0);
}

#[test]
fn constraint_subject_beside_a_lambda_that_moves_the_list_declines() {
    // FCS checks the lambda against the return annotation, whose domain is
    // the list's own `'k`, and moves that parameter's declaration to the
    // lambda's `'k` (`TcSimplePat`): the subject (#1) reports the lambda's.
    // The walk cannot tell which expected types reach a lambda or an object
    // expression's member, so it declines wherever one is annotated with a
    // bare variable; for a type's own list (whose members FCS checks against
    // copies of its parameters) that only over-declines.
    for src in [
        "let f<'k when 'k : comparison> (x: 'k) : 'k -> 'k = fun (y: 'k) -> y\n",
        "let outer () =\n    let f<'k when 'k : equality> (x: 'k) : 'k -> 'k = fun (y: 'k) -> y\n    ()\n",
        "type C() =\n    member _.M<'k when 'k : null> (x: 'k) : 'k -> 'k = fun (y: 'k) -> y\n",
        "type C<'k when 'k : null>() =\n    member _.M (x: 'k) : 'k -> 'k = fun (y: 'k) -> y\n",
        // An object expression's member is checked against its slot's type.
        "let comparer<'k when 'k : comparison> () =\n    { new System.Collections.Generic.IComparer<'k> with\n        member _.Compare(a: 'k, b: 'k) = compare a b }\n",
        "type C<'k when 'k : null>() =\n    member _.J = { new System.IComparable<'k> with member _.CompareTo (y: 'k) = 0 }\n",
    ] {
        assert_typar_unrecorded(src, "'k", 1);
    }
}

#[test]
fn constraint_subject_declared_twice_declines() {
    // `<'a, 'a>` declares `'a` twice in one list: the subject declines.
    let src = "let f<'k, 'k when 'k : comparison> (x: int) = x\n";
    assert_typar_unrecorded(src, "'k", 2);
}

// ---- range precision (leading-trivia regression) ----------------------------

#[test]
fn typar_decl_range_excludes_leading_whitespace() {
    // A space inside `<…>` before the typar (`type Box< 'T>`) attaches to the
    // `TYPAR_DECL` node as leading trivia. The binder's range must still be the
    // sigil-inclusive `'T`, not ` 'T` — else it sits one byte before FCS's span
    // and reads as a spurious divergence (the WellKnownAttribs.fs `'TFlags`
    // regression). `nth("'T", 0)` is the 2-byte `'T`, excluding the space, so a
    // node-range binder would fail this.
    assert_typar_use("type Box< 'T> = 'T -> 'T\n", "'T", 1, 0);
}

// ---- implicit parameters in a module-level `let` head ---------------------

#[test]
fn implicit_typar_is_declared_at_its_first_head_occurrence() {
    // FCS declares `'a` at the argument's annotation; the return type's
    // resolves there.
    let src = "let id (x: 'a) : 'a = x\n";
    assert_typar_use(src, "'a", 0, 0);
    assert_typar_use(src, "'a", 1, 0);
}

#[test]
fn implicit_typar_resolves_in_the_body() {
    // The lambda's `'a` is not its parameter's whole annotation, so FCS
    // does not move the declaration to it (`TcSimplePat`).
    let src = "let f (x: 'a, y: 'a) = fun (z: 'a * int) -> (x : 'a)\n";
    for n in 1..4 {
        assert_typar_use(src, "'a", n, 0);
    }
}

#[test]
fn implicit_typar_first_in_the_return_type() {
    // No argument mentions `'b`: the return type declares it.
    let src = "let f (x: 'a) : 'b * 'a = failwith \"\"\n";
    assert_typar_use(src, "'b", 0, 0);
    assert_typar_use(src, "'a", 1, 0);
}

#[test]
fn a_typar_only_the_return_type_names_is_not_carried_into_the_body() {
    // `fail` may generalise `'a` away (it is in no argument's type), after
    // which FCS declares a later `'a` afresh.
    let src =
        "let p (s: 'b) : 'a =\n    let fail (m: 'b) : 'a = failwith \"\"\n    (fail s : 'a)\n";
    assert_typar_use(src, "'a", 0, 0);
    assert_typar_unrecorded(src, "'a", 1);
    assert_typar_unrecorded(src, "'a", 2);
    assert_typar_use(src, "'b", 1, 0);
}

#[test]
fn an_expression_type_argument_declines_the_name() {
    // It may be a unit of measure (`FloatWithMeasure<'u>`).
    let src = "let f (x: 'a) = (Unchecked.defaultof<'a>, x)\n";
    assert_typar_unrecorded(src, "'a", 0);
    assert_typar_unrecorded(src, "'a", 1);
}

#[test]
fn implicit_typar_in_a_tuple_inside_a_tuple_declines() {
    // FCS declares `'a` at `z: 'a`: the inner tuple becomes a later match.
    let src = "let f ((x: 'a, y: 'a), z: 'a) = z\n";
    for n in 0..3 {
        assert_typar_unrecorded(src, "'a", n);
    }
}

#[test]
fn implicit_typar_beside_an_uncommitted_type_name_declines() {
    // FCS drops `Nope -> 'a` and declares `'a` at `y: 'a`.
    let src = "let f (x: Nope -> 'a) (y: 'a) = y\n";
    assert_typar_unrecorded(src, "'a", 0);
    assert_typar_unrecorded(src, "'a", 1);
}

#[test]
fn implicit_typar_declines_in_recursive_groups_and_modules() {
    // FCS declares the return type's `'a` afresh in each of these.
    for src in [
        "let rec f (x: 'a) : 'a = f x\n",
        "module rec M\nlet f (x: 'a) : 'a = x\n",
        "let rec f (x: 'a) = g x\nand g (y: 'a) = y\n",
    ] {
        assert_typar_unrecorded(src, "'a", 0);
        assert_typar_unrecorded(src, "'a", 1);
    }
}

#[test]
fn implicit_typar_in_an_attribute_or_object_expression_declines() {
    // FCS checks the attribute's `'a` apart from the head's, and names the
    // parameter at the object expression member's `'a`.
    for src in [
        "let f (x: 'a) =\n    let g ([<Foo((null : 'a))>] y) = y\n    g x\n",
        "let f (x: 'a) =\n    { new System.IComparable with\n        member _.CompareTo (y: 'a) = 0 }\n",
    ] {
        assert_typar_unrecorded(src, "'a", 0);
        assert_typar_unrecorded(src, "'a", 1);
    }
}

#[test]
fn a_parenthesised_or_multiplied_measure_argument_declines_the_name() {
    // FCS checks a parenthesised or `*` type at the kind expected of it, so
    // these `'u` are measures (FS0702), and it records nothing there.
    for src in [
        "let f (x: 'u) = (1.0 : float<('u)>)\n",
        "let f (x: 'u) = (1.0 : float<'u * 'u>)\n",
    ] {
        assert_typar_unrecorded(src, "'u", 0);
        assert_typar_unrecorded(src, "'u", 1);
    }
}

#[test]
fn a_divided_tuple_in_the_body_declines_the_name() {
    // FCS reports a `/` in a type tuple as an error, and reads a tuple
    // holding one as a measure where no kind is expected: the walk declines
    // the name wherever one is.
    let src = "let f (x: 'u) = (failwith \"\" : 'u / 'u)\n";
    assert_typar_unrecorded(src, "'u", 0);
}

#[test]
fn implicit_typar_beside_an_annotated_lambda_declines() {
    // FCS checks the lambda against the return annotation, whose domain is
    // the head's `'a`, and moves `'a`'s declaration to the lambda's
    // parameter, whatever that parameter's name (`TcSimplePat`).
    for (src, needle, count) in [
        ("let f (x: 'a) : 'a -> 'a = fun (y: 'a) -> y\n", "'a", 4),
        ("let id : 'a -> 'a = fun (x: 'a) -> x\n", "'a", 3),
        ("let f (x: 'a) : 'a -> 'a = fun (y: 'b) -> y\n", "'a", 3),
    ] {
        for n in 0..count {
            assert_typar_unrecorded(src, needle, n);
        }
    }
}

#[test]
fn implicit_typar_in_inline_il_declines() {
    // FCS declares the inline IL's `'a` afresh (FSharp.Core's array2.fs).
    let src = "let inline f (x: 'a) : 'a = (# \"ldarg.0\" (x : 'a) : 'a #)\n";
    for n in 0..4 {
        assert_typar_unrecorded(src, "'a", n);
    }
}

#[test]
fn implicit_typar_under_a_trailing_when_declines() {
    let src = "let f (x: 'a when 'a : comparison) (y: 'a) = y\n";
    for n in 0..3 {
        assert_typar_unrecorded(src, "'a", n);
    }
}

#[test]
fn implicit_typar_in_a_when_clause_of_the_body_declines() {
    let src = "let f (x: 'a) =\n    let g (y: 'b when 'b :> ('a -> 'a)) = y\n    g\n";
    for n in 0..3 {
        assert_typar_unrecorded(src, "'a", n);
    }
}

#[test]
fn implicit_typar_declines_only_the_name_that_breaks_the_rule() {
    // `'b` is in a non-simple argument; `'a` is not.
    let src = "let f (x: 'a) (Some (y: 'b)) : 'a = x\n";
    assert_typar_use(src, "'a", 1, 0);
    assert_typar_unrecorded(src, "'b", 0);
}

// ---- sound-deferral boundary ------------------------------------------------

#[test]
fn implicit_typar_of_a_local_let_is_unrecorded() {
    // Only a module-level `let` declares its implicit parameters.
    assert_typar_unrecorded("let g () =\n    let id (x: 'a) = x\n    id\n", "'a", 0);
}
