# Plan: type-parameter binding in name resolution

> **Status:** Slice 1 (type / `let` / `member` header typars) **delivered**.
> `when` clauses inside an explicit list, and the implicit parameters of a
> module-level `let` head, resolve too. `.fsi` `val` typars remain — see "Still to do". This slice completes the "member
> generic type parameters" tail noted in `docs/member-body-resolution-plan.md`.

## Why

The resolver interned a `type` name as a `DefKind::Type` binder and descended
into member bodies, but a **type parameter** (`'T` / `^T`) was never entered as a
binder. `resolve_type`'s `Type::Var` arm and `resolve_expr`'s `Expr::Typar` arm
were documented no-ops, and `typar_decls()` was consulted only as a boolean at
`resolve.rs`. So every `'T` use — in an abbreviation RHS, a field type, a member
signature, a member body, a binding annotation — deferred.

A categorised sweep of the resolution differential (the `resolve_divergence`
report over the FCS corpus, 2026-07-18) measured the cost: **`type-parameter`
was the second-largest in-file no-inference (B1) gap — 776 of 3306 deferred B1
uses**, of which 711 were genuine hand-written parameters (`'T` ×250, `'a` ×188,
`'Char`, `'TFlags`, …) and only 65 the generated `'gentype_*` of `fslexpars.fs`.
It sat behind only `value:local-or-param`.

The deferral was deliberate and sound (uses declined, never wrong-bound). This
slice makes them resolve.

## What FCS does (the ground truth this slice reproduces)

Read off `fcs-dump uses` over `let f<'T> (x: 'T) = x`:

- The declaring `<'T>` occurrence is itself reported as a **use**
  (`IsFromDefinition = false`) whose declaration is itself.
- Each `'T` use (the `(x: 'T)` annotation, an RHS/body occurrence) reports its
  declaration as the `<'T>` span.
- Every typar range is **apostrophe-inclusive** (`'T` = 2 cols): FCS keys typars
  on the sigil + name, not the bare name.

So the resolver must: intern each declared typar as a binder ranged over the
sigil-inclusive `'T`, self-record the declaring occurrence, and resolve every
use to it.

## Design: a separate typar namespace stack

Type parameters live in F#'s **type** namespace (disjoint from values) and are
**definition-scoped** (a member's `<'T>` is visible only inside that member) —
unlike the container-keyed `type_defs` map, which is visible container-wide. So
they are modelled as a stack of typar frames, `Resolver::typar_scopes:
Vec<Vec<(String, DefId)>>`, mirroring the value `scopes` stack:

- `DefKind::TypeParam` / `SemanticClass::TypeParameter` — the new binder kind
  (the LSP maps it to the standard `typeParameter` semantic-token type and hovers
  it as "type parameter"; it is not a document-outline symbol).
- `intern_typars(&TyparDecls) -> Vec<(String, DefId)>` — interns each typar as a
  `TypeParam` binder and self-records its declaring occurrence; the mirror of
  `define_type`. Returns the frame so a two-phase caller can re-activate it
  without re-interning.
- `enter_typars(Option<TyparDecls>) -> bool` / `leave_typars(bool)` — push/pop a
  frame (nothing for a non-generic header).
- `lookup_typar(name)` — binds only when **exactly one** open frame declares the
  name. A same-name collision across frames **defers**: F#'s shadow rule is
  context-dependent (a `member _.M<'T>` inside `type C<'T>` binds the *enclosing
  type*'s `'T`; a nested `let inner<'T>` inside `let outer<'T>` binds the *inner*
  — both verified against FCS), and modelling that split is a later slice, so a
  collision defers rather than risk a wrong bind (D5).
- `typar_occurrence(node)` — the sigil-start-to-name-end range and display text
  of a `'T`/`^T` occurrence, **derived from the tokens** so leading whitespace
  trivia the `TYPAR_DECL` node can span (`type X< 'T>`) does not shift the binder
  one byte off FCS's span.

`Type::Var` and `Expr::Typar` resolve their name against `lookup_typar` and
record at `typar_occurrence`'s range; a miss stays unrecorded (a sound deferral).

### Where the frames are pushed

- **Type headers** (`type Foo<'T>`): pushed around `resolve_type_defn` +
  `resolve_type_member_bodies`, so the abbreviation/record/union RHS and every
  member signature and body see the type's parameters.
- **Member headers** (`member _.M<'T>`): pushed inside `resolve_member_body`,
  nested above the type's, around the member's param annotations, return type,
  and body.
- **`let`/function headers** (`let f<'T>`): interned once in `prepare_binding`
  and activated around the head annotations there, then re-activated in
  `resolve_rhss` around the RHS (the two-phase binding split).
- **local `let` / class-`let` headers**: the same two-phase split in
  `prepare_local_bindings` / `resolve_local_let_rhss` (shared by block-`let` and
  a type's class-level `let` fields). Pushing these frames is what makes a nested
  generic `let` *shadow* an enclosing typar to a collision instead of silently
  leaking the outer binder into its body — the soundness fix for the nested case.

### `when` clauses inside an explicit list

The `when` clause of an explicit list on a type, an intrinsic augmentation, a
module `let`, a local `let`, a member or an abstract slot resolves with that
list's own frame open: each constraint's subject binds to the parameter the
list declares, and each type the clause names resolves as an annotation does
(`enter_typars`, `enter_type_typars`, `prepare_binding`,
`prepare_local_bindings`). An augmentation's clause is checked against the
header's own parameters, renamed or not, so `enter_type_typars` pushes the
header's frame for the clause, pops it, and then pushes the augmented type's
frame for the body. The inside of a member signature in a constraint (an SRTP
member constraint, or a default constructor's `(new : unit -> 'T)`) is left
unrecorded, and a name declared twice (in one list or in two open scopes)
declines as any use does.

### Implicit parameters in a module-level `let` head

A module-level `let` that is the only binding of a non-`rec` group, has no
explicit list and a plain name as its head, outside any `module rec` or
`namespace rec`, declares each undeclared type variable at its first
occurrence in the head, arguments left to right and then the return type
(`implicit_head_typars` in `prepare_binding`); its frame is pushed again
around the body. That order is known only where every occurrence of the name
in the head is in the return type or in a simple argument: a name or
wildcard with at most one annotation, or a tuple of them written directly as
the argument, bare or in one pair of parentheses. FCS turns any other
argument into a later match (`SimplePatsOfPat`), so a tuple inside a tuple
declares later. An annotation counts only if every type name in it committed,
since FCS drops an annotation naming a type it cannot resolve and declares at
a later one. A name declines if it occurs anywhere else in the head, in an
attribute, a `when` clause or an object expression anywhere in the binding
(FCS names the parameter at an object-expression member's occurrence, even
for the head's), or with both sigils. `typar_site_grid` pins FCS's answer
for each of these shapes.

## Testing

- **FCS-free** (`resolve_type_parameters.rs`): decl self-resolution, annotation /
  RHS / return-type / member-signature uses, member-shadows-type, the
  leading-whitespace range regression, and the implicit-generalisation
  sound-deferral boundary.
- **Differential** (`resolve_diff.rs` strict corpus): generic function, abbrev,
  return-annotation, and generic-union snippets — FCS asserts exact binder
  ranges.
- **Classifier** (`classify_diff.rs`): a typar snippet in the corpus, plus the
  `TypeParameter` case in the "commits each in-file category" coverage test.
- **Gate** (`resolve_corpus_diff.rs`): 22058 matches / **0 divergences** / 230
  alt-binders, B1 in-file coverage 882‰ (up from 867‰). The `MIN_*` floors were
  ratcheted to lock in the gain.

## Still to do

- **Implicit generalisation elsewhere** — a local or class `let`, a member,
  a `rec` group, and the shapes the module-level rule above declines.
- **Same-name shadow disambiguation** — a typar name declared in two open scopes
  currently *defers* (see `lookup_typar`). Modelling FCS's context-dependent rule
  (member re-declaration → enclosing type; nested `let` → inner) would recover
  those uses.
- **Signature files** — the explicit lists of a `.fsi` resolve where FCS
  certainly checks them (the rule is `signature_walk`'s module doc); implicit
  parameters, type names, and uses in a type that names a type remain.
- **Get/set & auto-property member typars** — rare; only the `Member` method arm
  is wired.
