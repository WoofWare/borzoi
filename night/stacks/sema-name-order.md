# One ordered list of name contributors

Stack `sema-name-order`. Branch: `claude/night/sema-name-order`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Today a type name or dotted path is tried under namespace prefixes in a fixed order: explicit opens, implicit opens, the enclosing namespace, the root. FCS has no such order. It reads one environment, written in turn by each imported assembly, the earlier files, the enclosing namespace, then this file's opens and declarations, and the newest entry that supplies the rest of the path wins. So we commit the wrong target in 22 pinned rows.

A naive reorder lost 627 answers because a prefix stops the whole walk when it merely holds something of the name, even something that cannot supply the path. This plan first pins FCS's answers in graders that replay without .NET. It then puts the prefix walks on one list with the order unchanged, and teaches each entry to say "provably absent" for the shapes behind the loss. Only then does it move the enclosing namespace, first for types and then for expressions. Import contests, project modules and `open` paths follow, and the ladder is deleted.

Of the 22 rows, 8 end as correct commits and 14 as declines with a stated reason: 4 where the winner is hidden in an assembly's auto-open module, 6 decided by reference order, and 4 where the winner is a project type sema has no target for. The review led me to cut three pieces of work that only turned declines into commits: hidden auto-open types, module-qualified case patterns, and ranking incomplete `open` prefixes. No line I found in the corpus manifest needs any of them.

**Watch out for:**

- Another session is writing the three graders this plan needs (`tier-replay`, `head-grid`, `names-in-scope`) on the branch `claude/night/sema-name-graders`. When you reach a stage that needs that work, run `git ls-remote origin 'refs/heads/claude/night/sema-name-graders*'`, fetch the branch and cherry-pick its finished commits onto yours. If the one you need isn't finished, do the stages that don't need it first, and look again.
- Another session is doing `exception-slot`, which only `slot-key` needs, on the branch `claude/night/sema-companion-rows`. When you reach a stage that needs that work, run `git ls-remote origin 'refs/heads/claude/night/sema-companion-rows*'`, fetch the branch and cherry-pick its finished commits onto yours. If the one you need isn't finished, do the stages that don't need it first, and look again.
- The plan's `unread-reference` stage is being done on `claude/night/sema-unread-references`, for issue 1782. Leave it alone. Leave out `pawprint-check` too, and say in each commit that the effect on WoofWare.PawPrint wasn't measured.
- Another session is changing how qualifiers are recorded in crates/sema/src/resolve/lookup.rs (`claude/night/sema-qualifiers`). Keep your edits there as small as you can.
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

## 1. The walks over opened namespaces read one list

Stage one-list of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** Every walk over OpenScope::imports reads one list of contributors, each with where it entered (an import, the enclosing namespace, or an open at its source position), its prefix and, for an implicit open, its assembly. The ordered walks are the expression walk and its unmodelled-open check in resolve_long_ident, the three walks in decide_type_path, earlier_file_type, assembly_case_pattern_reading, and the opens tier of opened_type_target. The order-blind scans are sig_screens_reading_impl, name_occupies_another_arity, attribute_candidate_unrulable, dropped_type_could_root_this_path, pattern_type_head_possible, namesake_declined_case_head_binds, namesake_below_arity_possible, assembly_case_slot_contested, assembly_case_head_contends_at_an_open and head_names_only_the_owner. The order is exactly today's. Walks over open_shortening_prefixes and the three open-position lists are not in this stage.

**First test.** A property test in name_order.rs: for any opens and enclosing namespace, the list's prefixes equal a written-out copy of today's ladder kept in the test. Example: `namespace N; open A; open B` gives B, A, the implicit opens latest first, N, root. Nothing answers differently, so nothing fails today beyond the type not existing.

**Done when.** Every sema and corpus-diff manifest is byte-identical, including the `cause@tier` text. The order-blind scans use an `every contributor` view, so only order-dependent callers name an order. walk_cost_scaling passes on macOS: contributors are asked by name through the existing tries, never built once per enclosing module.

**Files.** `crates/sema/src/resolve/name_order.rs`, `crates/sema/src/resolve.rs`, `crates/sema/src/resolve/assembly.rs`, `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/types.rs`, `crates/sema/src/resolve/state.rs`, `crates/sema/src/resolve/open_scope.rs`, `crates/sema/src/resolve/prescan.rs`, `crates/sema/src/resolve/decls.rs`, `crates/sema/src/resolve/model.rs`, `crates/sema/src/assembly_env.rs`, `crates/sema/src/lib.rs`, `crates/corpus-diff/src/lib.rs`, `crates/sema/tests/all/decline_cause.rs`, `crates/sema/tests/all/attr_resolution_diff.rs`

**Deletes.**

- Resolver::assembly_prefixes_by_priority
- Resolver::open_reading_prefixes
- Resolver::explicit_open_reading_prefixes
- Prescan::implicit_import_count
- DeclineTier (renamed ContributorKind, same label strings and order)

**Suites.** borzoi-sema, borzoi-corpus-diff

## 2. A project module does not occupy a bare type name

Stage project-module-not-a-type of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size S; changes behaviour.

**Claim.** For a bare type name, a reading whose path is exactly a project module no longer stops the walk when no project file declares a type, exception or abbreviation of that simple name. This includes a module's own name used inside it. A path that goes below a project module still declines.

**First test.** resolve_project.rs, pure Rust, with a hand-built env holding FSharp.Core's Map type. A.fs is `namespace N / module internal Map = let mine = 1`. B.fs is `module Use / open N / let f (x : Map<int, int>) = x`. We decline (project_type_path_shadow@explicit_open). FCS binds FSharp.Core's Map, as project_corpus.txt pins at WoofWare.Incremental's Skeleton.fs:174.

**Done when.** The Skeleton.fs:174 line becomes a match. A second test is added that passes today and must keep passing: an earlier file declares `namespace N / module internal Result`, and a later file in namespace N writes a bare `Result<int, string>`. That is the shape of the 37 `Result` losses, since WoofWare.PawPrint's Result.fs declares exactly that module. The comment in tier_order_diff.rs that blames an assembly auto-open module for the 37 is corrected.

**Files.** `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/assembly.rs`, `crates/sema/tests/all/resolve_project.rs`, `crates/sema/tests/all/tier_order_diff.rs`, `crates/corpus-diff/manifests/project_corpus.txt`

**Suites.** borzoi-sema, borzoi-corpus-diff

## 3. A hidden entity stops a type name only if its kind could bind it

Stage auto-open-by-kind of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size S; changes behaviour.

**Claim.** In decide_type_path, a child of a referenced [<AutoOpen>] module no longer stops the walk in two cases: a child that is an F# module, for a bare name; and a child type with no nested types that is not an abbreviation, for a dotted head. Everything else stops it as now: a child type of any arity for a bare name, an abbreviation, a module we only guess is one, and a child in a module with a dropped type. Attributes do not change, because attribute_candidate_unrulable asks its own name-only question. The case-pattern walk keeps today's test.

**First test.** tier_order_replay, SEnMEn/contributor-first: a bare type whose namespace also has an auto-open module holding a module of that name. We decline (assembly_auto_open_shadow@enclosing_namespace). FCS binds Tier.Enclosing.SEnMEn (pinned in KNOWN_DEFERRALS).

**Done when.** The 40 rows agree with FCS and no other tier row moves. A pure-Rust test shows a bare `Foo` whose only occupant is `[<AutoOpen>] module M = type Foo<'a>` still declines: because a type of any arity still stops a bare name, name_occupies_another_arity needs no change. Without this stage, types-own-namespace would lose the SNsMEn and VNsYEn rows, which commit correctly today.

**Files.** `crates/sema/src/assembly_env.rs`, `crates/sema/src/resolve/types.rs`, `crates/sema/tests/all/tier_order_diff.rs`, `crates/sema/tests/manifests/tier_order.txt`

**Deletes.**

- The 40 NAME_KEYED_SHAPE_BLIND rows of KNOWN_DEFERRALS and that constant

**Suites.** borzoi-sema, borzoi-corpus-diff

## 4. A project module or type stops an expression path only if it may supply it

Stage project-lacks-name of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size M; changes behaviour.

**Claim.** For `H.x` in expression position, a project declaration named H no longer stops the walk in three cases. (1) H is a project module that provably lacks x: an earlier file's by project_module_names_enumerable, or one this file has finished, outside a `rec` block, by the existing module_like_transparent_for. (2) H is the enclosing module's own name, used inside it outside a `rec` block. (3) H is an earlier file's type: a module or namespace further down may still supply the path, but a type further down may not commit past it. In (1) and (2) the assembly half at the same prefix is read next. Everything else declines as now. An augmentation's recorded path stops counting as a declaration in the module it names.

**First test.** resolve_project.rs with a hand-built env holding Microsoft.FSharp.Collections.Map.empty. A.fs is `namespace Demo / module internal Map = let mine = 1`. B.fs is `module Use / open Demo / let v = Map.empty`. We decline (project_path_shadow@explicit_open). FCS binds FSharp.Core's Map.empty, as it does for the same shape at Skeleton.fs:112 in project_corpus.txt.

**Done when.** The 34 `assembly-deferral qualified-access project_path_shadow@explicit_open` lines in project_corpus.txt become matches and no match is lost. This removes the main cause of the 627 losses: WoofWare.PawPrint's `module List` declares one function, so `List.rev` must fall through it, both from other files and inside that module. resolve_self_qualifier_gen_diff stays green, and a_rooted_head_declines_names_of_the_augmented_module now commits for both spellings. Dropping any one condition of a proof must fail a grid row.

**Files.** `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/assembly.rs`, `crates/sema/src/resolve/state.rs`, `crates/sema/tests/all/resolve_project.rs`, `crates/sema/tests/all/augmentation_head_grid.rs`, `crates/sema/tests/manifests/dotted_head_order_grid.txt`, `crates/corpus-diff/manifests/project_corpus.txt`

**Deletes.**

- AssemblyPath::SelfModuleShadowed for relative self-qualifiers

**Settles.** [1351](https://github.com/WoofWare/borzoi/issues/1351)

**Suites.** borzoi-sema, borzoi-corpus-diff

## 5. Type heads: the enclosing namespace is newer than every import

Stage types-own-namespace of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size S; changes behaviour.

**Claim.** For an annotation, an attribute, a bare constructor and the type head of a case pattern, the enclosing namespace ranks above every implicit open. Expression paths keep today's order through an explicit argument.

**First test.** tier_order_replay, TEnNs/contributor-first. We answer Tier.NsAuto.TEnNs. FCS answers Tier.Enclosing.TEnNs (verified row).

**Done when.** TEnNs, DEnNs, GEnNs and HEnNs (8 rows) commit FCS's target. SNsYEn and VNsMEn (4) move to KNOWN_DEFERRALS under HIDDEN_WINS, and VNsQ (2) under PROJECT_HIDDEN_WINS, each because sema has no target for the winner. SEnYNs and VEnMNs (4 declines) now commit. No other tier row moves and project_corpus.txt loses no match. The bare `Result` test from project-module-not-a-type still commits, which is why the 37 `Result` losses cannot recur.

**Files.** `crates/sema/src/resolve/name_order.rs`, `crates/sema/src/resolve/types.rs`, `crates/sema/src/resolve/lookup.rs`, `crates/sema/tests/all/tier_order_diff.rs`, `crates/sema/tests/all/resolve_case_pattern_gen_diff.rs`, `crates/sema/tests/manifests/tier_order.txt`, `crates/sema/tests/manifests/name_env_grid.txt`

**Deletes.**

- 14 rows of KNOWN_DIVERGENCES: TEnNs, DEnNs, GEnNs, HEnNs, SNsYEn, VNsMEn and VNsQ, in both orders

**Suites.** borzoi-sema, borzoi-corpus-diff

## 6. Expression paths: the same order

Stage exprs-own-namespace of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size S; changes behaviour.

**Claim.** For a dotted path in expression position, the enclosing namespace ranks above every implicit open, so every walk on the list uses one order.

**First test.** dotted_head_order_grid's replay, the cell where the enclosing namespace's assembly half and an implicitly opened namespace both hold module H with Leaf. We commit the implicit one. FCS binds the enclosing one (inferred from ImplicitlyOpenOwnNamespace running after CreateInitialTcEnv; head-grid pins it).

**Done when.** This is the reorder that cost 627. The gate is head-grid's rows for the loss shapes, which replay without .NET: `List.rev` past a project `module List` that lacks it, by all three routes, and `Event.map` past an earlier file's `type Event`, all commit. project_corpus.txt loses no match, and resolve_self_qualifier_gen_diff still commits its pure self-qualifiers. Do not merge it until pawprint-check has passed.

**Files.** `crates/sema/src/resolve/name_order.rs`, `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/assembly.rs`, `crates/sema/tests/manifests/dotted_head_order_grid.txt`, `crates/sema/tests/manifests/name_env_grid.txt`

**Deletes.**

- The per-position order argument added by types-own-namespace

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 7. An `open`'s own path is shortened in the same order

Stage open-order of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size S; changes behaviour.

**Claim.** The path written in an `open` or `open type` is shortened through explicit opens first, then the enclosing modules and namespace, then the implicit opens, then the root. Today the implicit opens come before the enclosing namespace. The checks for incomplete prefixes and dropped paths are unchanged.

**First test.** resolve_assembly.rs, pure Rust. The env has an implicitly opened namespace Imp and a namespace N, each holding a module Sub with Zero. The file is `namespace N / open Sub / module M = let x = Zero ()`. We bind Imp.Sub.Zero. FCS opens both and binds N.Sub.Zero, the newer (inferred from AddModuleOrNamespaceRefsContentsToNameEnv). Get FCS's answer before writing the code, with an earlier file's `namespace N / module Checked` against FSharp.Core's Operators.Checked.

**Done when.** open_shortening_matrix has that FCS-graded row, for `open`, and an `open type` row of the same shape. open_checked_binds_the_checked_conversions still passes. The plain copy of open_tier_candidates in nesting_reference.rs changes in the same commit. No corpus match is lost.

**Files.** `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/lookup/nesting_reference.rs`, `crates/sema/src/resolve/assembly.rs`, `crates/sema/src/resolve/open_scope.rs`, `crates/sema/tests/all/resolve_assembly.rs`, `crates/sema/tests/all/open_shortening_matrix.rs`

**Suites.** borzoi-sema, borzoi-corpus-diff

## 8. A contest between two references at import time declines

Stage import-order of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size M; changes behaviour.

**Claim.** Implicit opens and the assembly root are entered as each assembly is imported. When readings through them from two different references both complete the whole written path, or one completes it and the other cannot tell, the path declines with a new cause, import_order_unknown. Inside one reference the implicit open still beats the root. Two references that merely declare the head's namespace, such as System, are not a contest.

**First test.** tier_order_replay, TNsRo/contributor-first. We answer Tier.NsAuto.TNsRo. FCS answers the decoy's root TNsRo (verified row). After the change we decline.

**Done when.** The six plants decline in both reference orders, with the reason that reference order decides and the env does not know it. In decoy-first order they agree today by luck. A pure-Rust test has two references whose implicit opens supply one name. Before the change, count the corpus paths where two import-time readings from different references both complete, and put the number in the commit message: matches are recorded only as counts per file, so the manifest cannot show this. If the number is not zero, stop and ask.

**Files.** `crates/sema/src/resolve/name_order.rs`, `crates/sema/src/resolve/assembly.rs`, `crates/sema/src/resolve/model.rs`, `crates/sema/tests/all/tier_order_diff.rs`, `crates/sema/tests/all/tier_order_replay.rs`, `crates/sema/tests/manifests/tier_order.txt`, `crates/corpus-diff/manifests/generator_metrics.txt`

**Deletes.**

- The TNsRo, DNsRo, GNsRo, HNsRo, SNsYRo and VNsMRo rows of KNOWN_DIVERGENCES (6)
- decline::RISK_BELOW_THE_PLANT (its last 2 rows, SRoYNs and VRoMNs, take the new reason)

**Suites.** borzoi-sema, borzoi-corpus-diff

## 9. Module-shaped and contested manifest auto-opens join the list

Stage retained-imports of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** An [<assembly: AutoOpen>] target that is a module, or a namespace another reference also declares, is a contributor at import rank that answers 'cannot tell' for the heads it declares. A contributor's shadow risk becomes part of its answer, a borzoi_verdict::Lookup, so annotations and case patterns each make one walk with the same results as now.

**First test.** tier_order_replay in full: every MANIFEST_SURFACE and CONTESTED_DROPPED row must keep its exact verdict, for example TEnCo/contributor-first. Nothing fails today; the check is that no line moves.

**Done when.** All manifests are byte-identical. The contributor keeps the census label whole_walk so the `cause@tier` text does not move. A name-blind uncertainty still declines before the walk. A risk is still not asked once a partial reading is held.

**Files.** `crates/sema/src/resolve/name_order.rs`, `crates/sema/src/resolve/types.rs`, `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/assembly.rs`, `crates/sema/src/resolve/state.rs`, `crates/sema/src/assembly_env.rs`

**Deletes.**

- Resolver::prefixes_outranking_the_manifest_surface
- ShadowVeto
- Resolver::type_position_shadow_at
- The separate manifest walks in decide_type_path and assembly_case_pattern_reading

**Suites.** borzoi-sema, borzoi-corpus-diff

## 10. A module nested in a project [<AutoOpen>] module contests from its position

Stage project-auto-open-position of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size M; changes behaviour.

**Claim.** For a dotted head in type or expression position, a module nested in a project [<AutoOpen>] module is a contributor where FCS adds it: at the auto-open module's end in this file, and at the enclosing namespace or the `open` for an earlier file's. It answers 'cannot tell' unless project-lacks-name's proofs show it lacks the next segment.

**First test.** tier_order_replay, VExQ/contributor-first. We commit Tier.Explicit.VExQ.Marker. FCS binds the project's Tier.Enclosing.Hidden.VExQ.Marker (verified row). After the change we decline.

**Done when.** The two VExQ rows move to KNOWN_DEFERRALS under PROJECT_HIDDEN_WINS, with the reason that sema has no Resolution for a project type reached through a dotted path. The …P and …R controls still commit. In head-grid, `module M / [<AutoOpen>] module Ext = module Option = let mine x = x / let y = Option.map id None` still commits FSharp.Core's Option.map, and the same program with `map` declared in the nested module declines. No corpus match is lost.

**Files.** `crates/sema/src/resolve/name_order.rs`, `crates/sema/src/resolve/types.rs`, `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/open_scope.rs`, `crates/sema/src/resolve/decls.rs`, `crates/sema/tests/all/tier_order_diff.rs`, `crates/sema/tests/manifests/tier_order.txt`, `crates/sema/tests/manifests/dotted_head_order_grid.txt`

**Deletes.**

- The dotted half of Resolver::project_shadow_at
- The 2 VExQ rows of KNOWN_DIVERGENCES

**Suites.** borzoi-sema, borzoi-corpus-diff

## 11. Earlier files' modules are read in the same walk as assemblies

Stage earlier-files-in-order of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size M; changes behaviour.

**Claim.** In an expression path A.….x that an earlier file's module supplies, the reading committed is the newest contributor that supplies it. Explicit opens come first, latest first. Then the enclosing namespace, where the project's half beats the assembly's at one path. Then earlier files' root declarations, and last every import. A newer contributor that cannot tell declines the path. This file's own modules keep today's early check.

**First test.** dotted_head_order_grid's replay, the issue 1355 shape. Earlier.fs is `namespace Demo / module Calc = let Zero (x : int) = x`, the reference declares Outer.Demo.Calc.Zero, and the file is `namespace Outer / module M = let v = Demo.Calc.Zero 5`. We commit the earlier file's Zero. FCS binds Outer.Demo.Calc.Zero (issue 1355, cell Value / Plain / InOuter / Demo).

**Done when.** Both issue 1355 excuses in global_root_grid are gone and those cells commit or decline. The head-grid cell with an earlier file's N.Sub.f and `open A` holding A.Sub.f no longer commits N.Sub.f. If resolved_project_module changes, its plain copy in nesting_reference.rs changes in the same commit. project_corpus.txt loses no match, since a project module that lacks the name is skipped by project-lacks-name's proofs instead of stopping the walk.

**Files.** `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/lookup/nesting_reference.rs`, `crates/sema/src/resolve/name_order.rs`, `crates/sema/src/resolve/assembly.rs`, `crates/sema/tests/all/global_root_grid.rs`, `crates/sema/tests/manifests/global_root_grid.txt`, `crates/sema/tests/manifests/dotted_head_order_grid.txt`

**Deletes.**

- The earlier_file_qualified_member branch of resolve_long_ident
- The resolved_project_module / qualified_value_in commit ahead of the assembly walk, for earlier files' modules
- KnownWrong::EarlierRootOverEnclosing

**Settles.** [1355](https://github.com/WoofWare/borzoi/issues/1355)

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 12. This file's modules rank by where they are written

Stage own-modules-in-order of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size M; changes behaviour.

**Claim.** In an expression path, a module this file declares ranks above an explicit `open` written before it and below one written after it. Where the order of two contributors that both supply the path is not known, the path declines.

**First test.** resolve_project.rs with a hand-built env holding A.Sub.f. The file is `namespace N / module Sub = let f () = 1 / module M = open A; let v = Sub.f ()`. We commit this file's N.Sub.f. FCS binds A.Sub.f, because the `open` is newer (inferred from its source; head-grid pins it first).

**Done when.** The reverse order, `open A` and then `module Sub`, still commits this file's Sub.f. DeclKinds::module_pos already holds the module's position, and PR 462 has position ranking worth lifting. The property tests in nesting_reference.rs still make at least their minimum number of checked calls. project_corpus.txt loses no match.

**Files.** `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/lookup/nesting_reference.rs`, `crates/sema/src/resolve/name_order.rs`, `crates/sema/src/resolve/assembly.rs`, `crates/sema/src/resolve/state.rs`, `crates/sema/tests/all/resolve_project.rs`, `crates/sema/tests/manifests/dotted_head_order_grid.txt`

**Deletes.**

- The rest of the resolved_project_module commit ahead of the assembly walk
- as_written_vetoes_opens and the early root check in resolve_assembly_path_over

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 13. In an expression, every module or namespace is asked before any type

Stage containers-before-types of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size L; changes behaviour.

**Claim.** For `T.X` in expression position, every module or namespace named T is asked for X before any type named T. A type of this file (static member or case) or an earlier file's case commits only where every such container provably lacks X. A container that holds X commits if sema has a target for it, and declines if not. A container only a friend assembly could see declines unless the existence index rules X out. An earlier file's case also declines when an explicit `open` brings a referenced type named T, as it already does in patterns.

**First test.** resolve_type_members.rs, pure Rust, the issue 1415 program. Earlier.fs is `namespace Proj / type Leaf () = class end`. M.fs is `module M / type Proj = static member Leaf (x : 'a) = 0 / let v = Proj.Leaf ()`. We commit the static member. FCS records Proj as the namespace and binds Leaf's constructor (probed in the issue). We should decline, having no target for a project constructor reached this way.

**Done when.** The ignored test module_kept_names_bind_the_module_even_when_the_type_open_is_later runs and passes. Every wrong line of type_head_namespace_grid is gone, and its DemoMissing and ListMissing cells commit. HiddenLeaf still declines, under issue 1425. The earlier-file union cells (issue 475) commit only where FCS agrees. The query for names lent by auto-open modules reads the entity's kind, so a lent type is not a container. fast_head_contest_agrees_with_the_reference is replaced, not dropped, by a property test of the new container search against a plain copy, with the same minimum of 5000 calls. Pattern position is unchanged.

**Files.** `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/lookup/nesting_reference.rs`, `crates/sema/src/resolve/assembly.rs`, `crates/sema/src/resolve/name_order.rs`, `crates/sema/src/assembly_env/existence.rs`, `crates/sema/tests/all/resolve_type_members.rs`, `crates/sema/tests/all/resolve_qualifier_precedence_diff.rs`, `crates/sema/tests/all/global_root_grid.rs`, `crates/sema/tests/manifests/type_head_namespace_grid.txt`, `crates/sema/tests/manifests/dotted_head_order_grid.txt`, `crates/sema/tests/manifests/global_root_grid.txt`

**Deletes.**

- Resolver::head_contested_by_project_module and its plain copy in nesting_reference.rs
- Resolver::unopposed_owner's companion exception
- KnownWrong::SameFileTypeOverNamespace

**Settles.** [61](https://github.com/WoofWare/borzoi/issues/61), [475](https://github.com/WoofWare/borzoi/issues/475), [1357](https://github.com/WoofWare/borzoi/issues/1357), [1415](https://github.com/WoofWare/borzoi/issues/1415)

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 14. One ordering key replaces value_slot's position arithmetic

Stage slot-key of the plan for issue [1778](https://github.com/WoofWare/borzoi/issues/1778). Size L; no change in behaviour: manifests stay byte-identical.

**Claim.** Each scope entry and each recorded type definition carries one key for where it entered: its source position and, for something an `open` brought, which reading of that `open` supplied it and its place in that reading. Keys are only partly ordered. Two entries of one `open` through different readings, a declining mark, and an exception against its own fragment's types have no order. value_slot compares the newest constructible type's key with the value's, and no order gives the same 'unordered' result as now.

**First test.** A unit test in lookup.rs that the new comparison equals the old function on `let Color = 0 / type Color() = class end / Color` (evicted) and its reverse (held). Nothing fails today. Keep the old function, and the value_fold_order, ValueFold and ScopeEntry::open_pos it reads, under the surface-reference feature, and assert equality on every call, so each suite and the corpus gate compare the two.

**Done when.** All manifests are byte-identical. The equality assertion holds through borzoi-sema's suite, case_type_order_grid, namespace_block_type_grid, value_access_open_grid and the corpus gate. The pairs with no order are listed at the key's definition, each with a test. ladder-gone deletes the old function and what only it reads.

**Files.** `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/state.rs`, `crates/sema/src/resolve/indexes.rs`, `crates/sema/src/resolve/open_scope.rs`, `crates/sema/src/resolve/decls.rs`, `crates/sema/src/resolve/bindings.rs`, `crates/sema/src/resolve/types.rs`, `crates/sema/src/resolve/name_order.rs`

**Suites.** borzoi-sema, borzoi-corpus-diff
