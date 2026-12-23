# Graders for the order names are looked up in

Stack `sema-name-graders`. Branch: `claude/night/sema-name-graders`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Today a type name or dotted path is tried under namespace prefixes in a fixed order: explicit opens, implicit opens, the enclosing namespace, the root. FCS has no such order. It reads one environment, written in turn by each imported assembly, the earlier files, the enclosing namespace, then this file's opens and declarations, and the newest entry that supplies the rest of the path wins. So we commit the wrong target in 22 pinned rows.

A naive reorder lost 627 answers because a prefix stops the whole walk when it merely holds something of the name, even something that cannot supply the path. This plan first pins FCS's answers in graders that replay without .NET. It then puts the prefix walks on one list with the order unchanged, and teaches each entry to say "provably absent" for the shapes behind the loss. Only then does it move the enclosing namespace, first for types and then for expressions. Import contests, project modules and `open` paths follow, and the ladder is deleted.

Of the 22 rows, 8 end as correct commits and 14 as declines with a stated reason: 4 where the winner is hidden in an assembly's auto-open module, 6 decided by reference order, and 4 where the winner is a project type sema has no target for. The review led me to cut three pieces of work that only turned declines into commits: hidden auto-open types, module-qualified case patterns, and ranking incomplete `open` prefixes. No line I found in the corpus manifest needs any of them.

**Watch out for:**

- Another session, on `claude/night/sema-name-order`, is waiting for each of these and will cherry-pick it as soon as it's pushed. Push each one the moment it is finished.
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

## 1. Replay the tier corpus without .NET

Stage tier-replay of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size M; tests only, pinning what we answer today.

**Claim.** Every case of the tier corpus (318 plants in both reference orders) has FCS's answer and our verdict on one manifest line, and a pure-Rust run over hand-built entities reproduces our column.

**First test.** New group tier_order_replay, case TEnNs/contributor-first, using AssemblyEnv::from_synthetic_assemblies with entities generated from tier_corpus::corpus(). We answer Tier.NsAuto.TEnNs. FCS answers Tier.Enclosing.TEnNs (already verified in KNOWN_DIVERGENCES). The FCS column can be written without .NET: a case in none of the three existing tables is one where we agree or both sides are silent.

**Done when.** The replay gives the same verdict, decline cause and tier as tier_order_diff for every case. tier_order_diff also fails if FCS's answers differ from the manifest. No product file changes.

**Files.** `crates/sema/tests/all/common/tier_corpus.rs`, `crates/sema/tests/all/tier_order_replay.rs`, `crates/sema/tests/all/tier_order_diff.rs`, `crates/sema/tests/all/main.rs`, `crates/sema/tests/manifests/tier_order.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-sema

## 2. Grade every pair of providers of a dotted head

Stage head-grid of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size L; tests only, pinning what we answer today.

**Claim.** For a two-segment path H.Leaf in expression, pattern and type position, every unordered pair of H's providers is graded against FCS and pinned as we answer it today. The closed provider list is: an explicitly opened referenced namespace holding H as a module or as a class; the enclosing namespace's assembly half; an implicitly opened namespace; an assembly root; an earlier file's module in an opened namespace, the enclosing namespace or the root; an earlier file's type (class, record, union, enum) in the enclosing namespace; this file's nested module, written before the `open` and after it; this file's type (static member, union case, enum case); a module nested in a project [<AutoOpen>] module, from this file and from an earlier one. Each provider is crossed with whether it holds Leaf.

**First test.** dotted_head_order_grid, the cell where an earlier file's root module and the enclosing namespace's assembly half both hold Leaf, in expression position. We commit the earlier file's item. FCS binds the assembly's (issue 1355, reproduced with an ordinary name). Give each cell its own head name so one project per reference order holds them all, as tier_corpus does.

**Done when.** Every wrong line names its issue, or 1778 where no issue covers it. One such cell is known from the code: an earlier file's N.Sub.f against `open A` with A.Sub.f inside namespace N. Cells with one provider must commit. These shapes are rows with FSharp.Core as the other side: `List.rev` beside a project `module List` that lacks `rev`, reached through the enclosing namespace, through an `open`, and from inside that module; `Event.map` beside an earlier file's `type Event`; `Option.map` beside a `module Option` nested in this file's [<AutoOpen>] module, with and without its own `map`. A pure-Rust replay reads FCS's column, as in tier-replay. type_head_namespace_grid is lifted from commit dd6e4436a without its product change and re-pinned to main.

**Files.** `crates/sema/tests/all/common/head_corpus.rs`, `crates/sema/tests/all/dotted_head_order_grid.rs`, `crates/sema/tests/all/type_head_namespace_grid.rs`, `crates/sema/tests/all/common/mod.rs`, `crates/sema/tests/all/main.rs`, `crates/sema/tests/fixtures/head_order_env/`, `crates/sema/tests/fixtures/head_order_decoy_env/`, `crates/sema/tests/fixtures/global_root_env/Fixture.cs`, `crates/sema/tests/manifests/dotted_head_order_grid.txt`, `crates/sema/tests/manifests/type_head_namespace_grid.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-sema

## 3. Grade every name FCS has in scope (issue 1113)

Stage names-in-scope of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size L; tests only, pinning what we answer today.

**Claim.** At the end of each program in a closed table, every name FCS lists as in scope is used bare in expression, type and pattern position, and we name FCS's symbol or decline. The table crosses a plain module, a namespace a reference also declares, a namespace holding project modules named List, Map, Option and Result, and `open System`, over FSharp.Core and one BCL assembly.

**First test.** name_env_grid over the tier fixtures, at the end of `namespace Tier.Enclosing / open Tier.Explicit / module Probe =`. A new fcs-dump op calls GetDeclarationListSymbols with an empty partial name to list the names, the harness appends one probe per name, and the existing `uses` op answers them. For TEnNs FCS binds Tier.Enclosing.TEnNs and we bind Tier.NsAuto.TEnNs, which is pinned as wrong.

**Done when.** The manifest pins one verdict per (program, position, name). The completion list only supplies names, because it hides shadowed entries; the answers come from `uses`. The run fails if any program lists fewer names than its pinned count.

**Files.** `tools/fcs-dump/Program.fs`, `crates/sema/tests/all/name_env_grid.rs`, `crates/sema/tests/all/common/mod.rs`, `crates/sema/tests/all/main.rs`, `crates/sema/tests/manifests/name_env_grid.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Settles.** [1113](https://github.com/WoofWare/borzoi/issues/1113)

**Suites.** borzoi-sema
