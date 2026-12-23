# Printer tickets that waited for the refusals to go

Stack `print-after-refusals`. Branch: `claude/night/print-after-refusals`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**This stack starts somewhere else.** It follows a finished stack. Start from the tip of its branch: `git fetch origin claude/night/print-checker-refusals && git switch -c claude/night/print-after-refusals FETCH_HEAD`. The code has moved on since the tickets were written, so check each one against what that branch changed.

**Why these belong together.** The finished stack `print-checker-refusals` changed the types these build on.

## 1. print lowering: a binding's return type lowers to an annotation on its body, which a let rec checks differently

Issue: [1568](https://github.com/WoofWare/borzoi/issues/1568). Size M. Value: missing answer.

**Claim.** `tree::Binding` holds an optional return type and the printer writes it on the binding, `let rec f (x) : (T) = (e)`, for every head (name, function, pattern) and every place a `Binding` sits. The lowering reads a written return type back into that field, and reads an annotation on the body as an annotation on the body. The types of `use`, `use!`, `let!` and `and!` binders, and attributes on a return type, are outside the claim.

**First test.** Pure Rust, in check_level.rs beside the other lowering tests: print `lower_whole("let rec h (x: int) : float = h x\n")`. Now the annotation is on the body: `let rec h ((x) : (int)) = (((h) (x)) : (float))` in shape. Wanted: `let rec h (...) : (float) = (...)`. Also hold that `let rec h (x: int) = (h x : float)` lowers to a different tree from it; today the two trees are equal. With FCS: a PAIR whose original is `let rec h (x: int) : float = if x = 0 then 1.0 else 2.0 * h (x - 1)`, `Printing::Printer`, verdict `same`; today it would be `differ uses` (FCS counts 13 uses against 12, as measured in the issue).

**Files.** `crates/print/src/tree.rs`, `crates/print/src/print.rs`, `crates/print/AGENTS.md`, `crates/print/tests/all/stack_bound.rs`, `crates/cst/tests/all/common/normalised_ast/model.rs`, `crates/cst/tests/all/common/normalised_ast/from_cst.rs`, `crates/cst/tests/all/common/normalised_ast/from_fcs.rs`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/mod.rs`, `crates/cst/tests/all/print_roundtrip/generate.rs`, `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/cst/tests/all/print_roundtrip/reach.rs`, `crates/cst/tests/all/print_roundtrip/compiled_name.rs`, `crates/cst/tests/all/print_roundtrip/check_level.rs`, `crates/cst/tests/manifests/print_roundtrip_corpus.txt`, `crates/cst/tests/manifests/print_check_level_corpus.txt`

**Suites.** borzoi-print, borzoi-cst

**Note.** It was left out of the first stacks for this reason, which may now be out of date: after foundation 1780. The fix puts a return type in `tree::Binding`, so it edits `Binding::new` and the generators' `binding` productions, which stage C3 rewrites when it deletes the CompiledName refusal. It should also start from the print-lowering stack: 1570 changes `Printer::binding` and `binding_body` there, and 1563 adds the type field on `NormalisedBinding` that this needs filled for every keyword. The cheap alternative the issue allows, declining recursive bindings with a return type, would have to be undone for Myriad's plugins, which write them.

**What the first reader found on 1568.** The normalised binding has no return type: both projectors read only the `Typed` wrapper that FCS puts on the body. The lowering therefore turns `let rec f x : T = e` into an annotation on the body, and `tree::Binding` has nowhere to hold it. For a recursive binding FCS checks the two differently, in one case with an error. Root cause: crates/print/src/tree.rs::Binding has no return type, and crates/cst/tests/all/common/normalised_ast/model.rs::NormalisedBinding drops SynBinding.returnInfo. So crates/cst/tests/all/print_roundtrip/lower.rs::binding_body cannot tell `let f x : T = e` from `let f x = (e : T)`. The issue also allows declining recursive bindings that have a return type. I recommend holding it in the tree instead: Myriad's plugins write recursive functions with return types, so a decline would have to be undone on #1742's path. #1745 needs the same optional return type for members.

Add a field such as `return_type: Option<NormalisedType>` to NormalisedBinding, filled by both projectors. In from_fcs.rs it is SynBinding field 8, an option of SynBindingReturnInfo. Keep the Typed wrapper on the body and unwrap it in binding_body only when the field is Some and the keyword is no bang form. A bare `let x = 1 : int` has the wrapper and no return info, so the wrapper alone is not enough.

The new field is compared across the whole parser differential, including bang binders and members, so run the parser-corpus-diff step as well as print-roundtrip.

comp_binding lowers `use x : T = e` through UseBinding, which has no place for the type. Leave that as it is, or decline it by name.

The issue's second form has declared type parameters, which binding_body does not take, so it is unreachable from a corpus file today.

crates/print/src/print.rs and tests/all/stack_bound.rs call Binding::new, as do four files under print_roundtrip. #1780 removes the refusal from Binding::new but not the holder, so the two overlap only in that function.
- crates/print/src/tree.rs:1222 `pub struct Binding<V: Version> { attributes, is_inline, head, body }`, with no return type
- crates/cst/tests/all/common/normalised_ast/from_cst.rs:1859 comment `without modelling `returnInfo` as a distinct field`
- crates/cst/tests/all/common/normalised_ast/from_fcs.rs:1846 doc lists returnInfo among SynBinding's fields; fcs_binding never reads field 8
- crates/cst/tests/all/print_roundtrip/check_level.rs:617 the polymorphically recursive pair, verdict `printing-errors FS0001 FS0043`
- crates/cst/tests/manifests/print_check_level_corpus.txt: Verify13043.fs `differ uses`
- WoofWare.Myriad4/ConsumePlugin/GeneratedMapArgs.fs:461 `let rec leafIds (tree : ErasedTree) : int list =`

## 2. print tests: the typed generator draws no active pattern's argument that names a binder of its own parameter list

Issue: [1680](https://github.com/WoofWare/borzoi/issues/1680). Size M. Value: test gap.

**Claim.** For the parameter lists the typed generator draws (one or two curried parameters, each annotated whole), it keeps a list whose active-pattern argument names one of the list's binders exactly when that argument still has its parameter's type in the scope FCS gives it. That scope is modelled and held to FCS at all ten versions by a closed table. A census fails if the default run draws no such list. Lists the model finds ill-typed stay filtered out.

**First test.** In `print_roundtrip::typed::an_argument_is_read_in_the_scope_around_its_pattern`, change the check from "the filter refuses every row" to "the filter admits a row exactly when it is pinned Read::Accepted". The smallest failing row is `fun ((c, Keep c y) : int * int) -> y` over the prelude's `c : bool`. Today `args_clear_of_binders` returns false for it, while FCS accepts it at all ten versions (already pinned by that test). Then add rows where the captured name has the right type, such as `fun (c : bool) (Keep c y : int) -> y` and `fun (y : int) (DivBy y _ : int) -> y`. FCS should accept both; I inferred that from SyntaxTreeOps.fs and didn't run it.

**Files.** `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/cst/tests/all/print_roundtrip/reach.rs`, `crates/print/AGENTS.md`

**Suites.** borzoi-cst

**Note.** It was left out of the first stacks for this reason, which may now be out of date: after foundation 1780. Two rows of its pinned table can't be built until stage C5 removes the refusal in `Params::new`, and stage T3 rewrites the rules by which the typed generator draws parameter lists, next to the filter this replaces.

**What the first reader found on 1680.** The typed generator still rejects every parameter list in which an active pattern's argument names something the list binds, including one FCS accepts. So the checker never grades such a list. 1780 would rewrite the neighbouring filters and two rows of the pinned table, but it doesn't add the missing scope model. Root cause: print_roundtrip::typed::args_clear_of_binders compares names only. It has no model of the scope FCS gives a parameter's arguments, so it rejects any argument that names a binder. Test-only; no product code changes. The scope rule, read from SyntaxTreeOps.fs: every parameter becomes a lambda argument first, and the non-simple patterns are then matched inside all the lambdas, in parameter order. So an argument in parameter i sees the outer scope, plus the name of every parameter that is a lone name or has an `as name` alias (looking through annotations), earlier or later, plus whatever the non-simple patterns of earlier parameters bind. A tuple with its own annotation is one pattern, so its elements don't see each other. A bare tuple is split into one parameter per element. A lone upper-case name needs a row of its own (`altNameRefCell`).

The simplest build keeps the draw and replaces the filter: re-check each argument with the existing `is_arg` against the modelled scope. Five sites use the filter (around typed.rs:1474, 2158, 2176, 3113, plus `admitted_params`), and `a_parameter_whose_argument_names_its_binder_is_refused` must be restated.

The 1780 dependency is about order, not logic. `Params::new` currently refuses a later parameter that binds a name the first one spells (the two `Read::NoTree` rows), so those lists can't be drawn until 1780 removes that, and 1780 rewrites the adjacent "a name bound twice" filters. The branch for 1560 also edits typed.rs and reach.rs. Low value compared with product bugs.
- crates/cst/tests/all/print_roundtrip/typed.rs:3602 fn args_clear_of_binders: "!used.iter().any(|u| bound.contains(u))"
- crates/cst/tests/all/print_roundtrip/typed.rs:3600 "by rules this generator does not model (#1680)"
- crates/cst/tests/all/print_roundtrip/typed.rs:5161 an_argument_is_read_in_the_scope_around_its_pattern: row "the other element of a tuple annotated whole" is Read::Accepted, and the test fails if args_clear_of_binders admits it
- crates/print/AGENTS.md:60 "draws no argument naming what the parameters bind (#1680)"
- fsharp src/Compiler/SyntaxTree/SyntaxTreeOps.fs:399 SimplePatsOfPat and :436 PushCurriedPatternsToExpr (foldBack pushes each match inside the lambdas)

## 3. print tests: a corpus check-level differential, the check of a file as written against the check of its printing

Issue: [1565](https://github.com/WoofWare/borzoi/issues/1565). Size L. Value: test gap.

**Claim.** The check-level sweep has a second tier at F# 11.0. Each `.fs` or `.fsx` corpus file that lowers with at least one declaration kept and at least one dropped is compared with its printing after the dropped declarations' own text is blanked in the original. The blanked original must check with no error, else the file has no line. Each verdict is pinned in an exact manifest of its own. A file whose dropped declarations can't be mapped one to one to source ranges is left out and counted.

**First test.** In corpus.rs beside `a_file_with_a_conditional_directive_has_a_check_level_verdict`: a file `let a = 1\nlet b = struct (1, 2)\n`. The lowering drops b (`expr: struct tuple`), so `check_level_file` gives no verdict today. The second tier must give `same`, comparing `let a = 1` followed by blanks with the printing of a alone. A second case plants a difference beside a drop: `let x = fun (1.0 | 2.0) -> 1` and the same b must give `differ definitions` until #1570 lands. FCS supplies both verdicts; the second is the one the PAIRS table already pins for that shape. The blanking function itself can have a pure Rust test first: the output has the source's length and line breaks, and parses with no error to exactly the kept declarations.

**Files.** `crates/cst/tests/all/print_roundtrip/corpus.rs`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/check_level.rs`, `crates/cst/tests/manifests/print_check_level_partial_corpus.txt`, `crates/print/AGENTS.md`, `tools/ci/corpus-sweeps.sh`

**Suites.** borzoi-cst

**Note.** It was left out of the first stacks for this reason, which may now be out of date: after foundation 1780. The second tier must know which declarations were dropped, which means changing `decls_lossy` and its tally; stages C2 and C8 delete most of that function, and T2 changes the check-level sweep. It is also size L and needs FCS from its first test, so it would take most of one session's night.

**What the first reader found on 1565.** The grader the issue proposes exists and runs in CI for files that lower whole at F# 11.0. The maintainer's comment of 17 December leaves two parts here: files with dropped declarations, and the other language versions. The code does neither. I scoped this item to the first. Root cause: crates/cst/tests/all/print_roundtrip/corpus.rs::whole_tree admits only files with no dropped declaration. crates/cst/tests/all/print_roundtrip/lower.rs::Tally records why each declaration was dropped but not which one, so nothing can blank the same ones in the source. Low priority for tonight: it needs the .NET oracle from its first test, and it grades tooling. The fixes in #1568, #1569, #1570 and #1563 are worth more.

The normalised AST has no source ranges, so the work is pairing each dropped NormalisedDecl with its CST declaration, including inside nested modules and namespaces. A dropped member of a recursive group drops the whole group, so blank the whole group.

The issue measured 3,214 of 3,652 partial files as blankable and 597 of those as checking clean, so expect the sweep to add well over a minute on a loaded machine.

Other versions need a `check-currencies` op in tools/fcs-dump-legacy. Give them their own issue, and then close this one.

One of the comment's stale notes is already fixed: .github/workflows/ci.yml now describes the check-level half. The `~1.5 min` in corpus-sweeps.sh and in the `#[ignore]` reason in corpus.rs is still there and can be corrected here.

The new manifest's name is my suggestion.
- crates/cst/tests/all/print_roundtrip/corpus.rs:106 `(tally.kept > 0 && tally.dropped.is_empty()).then_some(tree)`, so a file with a drop has no verdict
- crates/cst/tests/all/print_roundtrip/corpus.rs `fn every_clean_whole_file_keeps_its_check_level_verdict`: the first tier
- crates/cst/tests/all/print_roundtrip/symbols.rs:209 `lang: LanguageVersion::DEFAULT`: one version only
- `check-currencies` is in tools/fcs-dump/Program.fs and not in tools/fcs-dump-legacy
- tools/ci/corpus-sweeps.sh:39 `"cst print-roundtrip"              # ~1.5 min` still stands
- issue comment, 2026-12-17: `Still to do here - The second tier: files with dropped declarations`
