# Type and module pairs below the head, and an exception after a class

Stack `sema-companion-rows`. Branch: `claude/night/sema-companion-rows`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Today a type name or dotted path is tried under namespace prefixes in a fixed order: explicit opens, implicit opens, the enclosing namespace, the root. FCS has no such order. It reads one environment, written in turn by each imported assembly, the earlier files, the enclosing namespace, then this file's opens and declarations, and the newest entry that supplies the rest of the path wins. So we commit the wrong target in 22 pinned rows.

A naive reorder lost 627 answers because a prefix stops the whole walk when it merely holds something of the name, even something that cannot supply the path. This plan first pins FCS's answers in graders that replay without .NET. It then puts the prefix walks on one list with the order unchanged, and teaches each entry to say "provably absent" for the shapes behind the loss. Only then does it move the enclosing namespace, first for types and then for expressions. Import contests, project modules and `open` paths follow, and the ladder is deleted.

Of the 22 rows, 8 end as correct commits and 14 as declines with a stated reason: 4 where the winner is hidden in an assembly's auto-open module, 6 decided by reference order, and 4 where the winner is a project type sema has no target for. The review led me to cut three pieces of work that only turned declines into commits: hidden auto-open types, module-qualified case patterns, and ranking incomplete `open` prefixes. No line I found in the corpus manifest needs any of them.

**Watch out for:**

- In flight: Nothing in the merge queue or the listed open sessions touches crates/sema/src/resolve
- In flight: Issue 1121 (found, proved absent or unknown): retained-imports uses borzoi_verdict::Lookup in the same functions, so do not convert lookup.rs or assembly.rs in parallel
- In flight: Issue 1782 (what an env is missing becomes a constructor argument): unread-reference reads the same fact, so whichever lands second rebases
- In flight: Issue 1783's qualifier model should wait for this plan, since the entity a qualifier names is the head lookup changed here
- In flight: PR 462 (stopped): lift its position ranking of nested modules for own-modules-in-order; PRs 335 and 461 edit the same files and will conflict
- In flight: Branch claude/issue-1357-type-member-namespace-head (commit dd6e4436a, no PR): lift its grid in head-grid and leave its product change
- In flight: PR 1421 (stopped): its module_suffix_name_grid is a source of shapes for companion-rows
- Risk: CI does not measure the 627 figure: the corpus has WoofWare.PawPrint.Domain but not WoofWare.PawPrint itself. pawprint-check needs .NET, a clone, a restore and a build, so a small cloud machine cannot run it as it stands. Until it has run, exprs-own-namespace and ladder-gone are not finished.
- Risk: What caused the 37 `Result` losses is read from source, not re-measured. The comment in tier_order_diff.rs blames an assembly auto-open module, but at that revision Domain's two auto-open modules hold no `Result`, while the main project declares `module internal Result`. pawprint-check settles it.
- Risk: auto-open-by-kind, project-module-not-a-type and project-lacks-name turn declines into permission to read on, so an incomplete 'provably absent' proof becomes a wrong commit. Each condition of a proof needs a row that fails when the condition is removed.
- Risk: Several FCS answers are inferred from its source, not run: the enclosing namespace against an implicit open in an expression and in an `open` path, and an `open` written after this file's own module. Pin FCS first. If it disagrees, change the claim, not the test.
- Risk: The review asked for a new proof that a module this file declares lacks a name. It is right that project_module_names_enumerable refuses such modules, but module_like_transparent_for already proves this for finished modules outside `rec`, so the plan reuses it.
- Risk: The review asked for a rank per kind of name at an assembly's root, and for name_occupies_another_arity to read auto-open modules. Neither is needed now: the stage that committed hidden types is cut, and a hidden type of any arity still stops a bare name.
- Risk: unread-reference may hide a lot in a workspace with an unbuilt project reference: after an `open`, names from earlier opens and earlier files decline. The correctness ruling accepts this, but users will notice until references resolve from source (issue 1103).
- Risk: The list must be asked by name through the existing tries. Building an entry per enclosing module makes resolution quadratic in nesting, which walk_cost_scaling catches only on macOS.
- Risk: nesting_reference.rs holds plain copies of the project-module, open-path and head-contest searches, and unit tests compare every call with them. A stage that changes one of those searches changes its copy in the same commit, or the crate's own tests fail.
- Risk: A new decline cause adds lines to generator_metrics.txt, and a cause that moves tier rewrites `cause@tier` text in the corpus manifests without changing an answer. Review manifest diffs for match-to-deferral moves first.
- Risk: earlier-files-in-order, own-modules-in-order, containers-before-types and slot-key all rewrite parts of lookup.rs, so they run one after another. open-order, unread-reference, exception-slot and companion-descent touch nearby code and may need a rebase.
- Risk: 348 corpus declines (case_pattern_head_occupied@explicit_open), the largest guard in the census, look like enum patterns such as TypeAttributes.NestedAssembly. This plan does not touch them and they deserve their own issue.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. A bare name after a class and then an exception of one name declines

Stage exception-slot of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size S; changes behaviour.

**Claim.** In expression position, a bare X declines where the same block declares a non-generic class X and then `exception X`. We do not model which of the two FCS leaves in the slot. A generic class, a later block, and the exception written first keep today's answers.

**First test.** resolve_exceptions.rs, pure Rust: `namespace C / type X() = class end / exception X of int / module Here = let v = X`. We commit the exception. FCS binds the class (pinned as classThenException/sameBlock).

**Done when.** The pinned cell declines and its excuse is deleted. genericClassThenException still commits. The corpus gate shows no lost match.

**Files.** `crates/sema/src/resolve/lookup.rs`, `crates/sema/tests/all/resolve_exceptions.rs`, `crates/sema/tests/all/namespace_block_type_grid.rs`

**Deletes.**

- EXCEPTION_AFTER_CLASS in namespace_block_type_grid.rs

**Settles.** [512](https://github.com/WoofWare/borzoi/issues/512)

**Suites.** borzoi-sema

## 2. Pin type-and-module pairs below the head

Stage companion-rows of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size M; tests only, pinning what we answer today.

**Claim.** The companion corpus also plants a type and a module of one name at an inner segment, under a namespace and under a module, with the module's suffix explicit and implied, in expression and type position. Each row is pinned as we answer it today.

**First test.** companion_head_diff: a reference with `namespace Lib / module A = type B() … / module B = let v = 1`, used as `Lib.A.B.v`. We record B as the type and decline v. FCS binds B as the module (issue 1336). The row goes in KNOWN_WRONG_TARGETS under that issue.

**Done when.** Every wrong row names issue 1336. The comparison carries the symbol's kind, because a type and its module render the same full name. PR 1421's module_suffix_name_grid is a source for shapes, not a dependency.

**Files.** `crates/sema/tests/all/common/companion_corpus.rs`, `crates/sema/tests/all/companion_head_diff.rs`, `crates/sema/tests/fixtures/companion_env/`

**Suites.** borzoi-sema

## 3. Below the head, commit whichever of a type and its module supplies the rest

Stage companion-descent of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size M; changes behaviour.

**Claim.** At any segment of an assembly path after the first and before the last, and at a top-level segment that is not the last in type position, a type and a module of one name are both read. The segment names the type if the type supplies the rest, otherwise the module if that does. FCS searches types first there in both positions. If neither provably does, the segment declines.

**First test.** resolve_assembly.rs with hand-built entities for the companion-rows shape: `let x = Lib.A.B.v`. We record Entity(type Lib.A.B) at B. FCS records module Lib.A.B and binds v (issue 1336).

**Done when.** No companion row is wrong in expression or type position, including `(x: Lib.M.T)` with `type M` beside `module M`. Each of the 32 QUALIFIED_BOTH rows (`Companion.Enclosing.C.Tail`, held by both the type and the module) commits the type's member, as FCS does. The change is inside one contributor's answer, so it does not affect order and cannot bring back the 627 losses. project_corpus.txt loses no match.

**Files.** `crates/sema/src/resolve/assembly.rs`, `crates/sema/tests/all/resolve_assembly.rs`, `crates/sema/tests/all/companion_head_diff.rs`

**Deletes.**

- The issue 1336 rows of KNOWN_WRONG_TARGETS
- The 32 QUALIFIED_BOTH rows of KNOWN_GAPS and that constant

**Settles.** [1336](https://github.com/WoofWare/borzoi/issues/1336)

**Suites.** borzoi-sema, borzoi-corpus-diff
