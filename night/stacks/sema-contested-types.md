# A path that more than one type could mean names no type

Stack `sema-contested-types`. Branch: `claude/night/sema-contested-types`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** **Converted today.** `crates/verdict` has `Verdict` and `Lookup`, with laws and a source pin. Three lookups use them: `ParsedProject::define_constants()`, `ParsedProject::project_references()` (both folded into the served build in `lsp/src/workspace.rs`) and sema's `attribute_candidate`. `PropertyRead`, `ItemMetadataValue`, `BaseEdge` and `StaticLookup` already keep "absent" and "can't tell" apart in enums of their own, so they stay.

**What is wrong.** I read the code and ran nothing.
- Inference reads a type by dotted path from an index where the first assembly listed wins. `lookup_type_if_certain` checks for dropped types but not for two assemblies declaring the same path. A member access on a property of such a type can bind the other assembly's member.
- Member completion reads the same index with no check at all.
- `tfm_choice` seeds the first entry of `TargetFrameworks` even when the evaluator says the value may be wrong. The LSP can then serve an inner build MSBuild doesn't have.
- An assembly env claims to be complete until the host corrects it (1782).
- The Compile list is a public value beside a public flag, and the LSP sets that flag on a copy to say something the evaluator didn't.

**What changes.** The three wrong answers become declines, each with a grader stage before it or a failing test. The env is told what it lacks when it is built. The Compile list becomes a verdict and its raw fields go private. Then a test lists every remaining `Option` or `bool` lookup with a written reason, and sema's unread public methods are removed.

**What I cut after the review.** I cut four pieces with no wrong answer behind them:
- the three-valued `type_at`: all four of its callers decline on `None` and none reads the difference;
- hiding the raw property values;
- the verdict over the facts read off the documents;
- the half of 1120's scan that asks for a grader.

**Which of the six are worth doing now.**
- **1782:** all of it, and it closes.
- **1112:** the Compile list only.
- **1120:** sema's half of the reader check.
- **1122, 1123 and 1124:** not now.

1121 itself stays open. It can close when 1778 has removed the rows marked `raw` for the resolver, 1112's rest is done, and the maintainer accepts a test in place of a clippy failure.

**Watch out for:**

- In flight: 1779 (delete possible rejections): it edits `ParsedProject`, `evaluator.rs`, `project_deferral.rs` and several of the msbuild tests in `compile-private`. If its branch exists, start `compile-verdict` from its tip. If not, go ahead, but leave `rejection`, its docs and `rejection.rs` alone.
- In flight: 1781 (delete the package capture): it removes six fields of the same struct. Don't convert, rename or re-document them here.
- In flight: The LSP's stamps and caches (1770, 1771, 1768, 1730, 1667, 1277, then PR 1243): they edit `semantic.rs` and `workspace.rs`. `env-missing` changes the signature of `build_env_from_dll_paths`, and `compile-verdict` changes `workspace.rs`, so expect conflicts. Neither touches stamps, read sets or cache keys.
- In flight: 1778 (one ordered list of contributors): it should start from `env-missing` and `contested`. This plan leaves every raw index read under `crates/sema/src/resolve/` alone and lists them for it.
- In flight: PRs 1787 and 1795 touch msbuild but none of the types here. No wait is needed.
- Risk: I read the code and ran nothing. The wrong answers behind `contested` and `tfm-plural` come from following the code, so each has a grader stage first. If a grader shows no wrong cell, drop the change and keep the grader.
- Risk: I left the reviewer's fix aside in one place. For a path whose only type is internal they asked for a third cause and a decline. No other type could be meant there, so I found no wrong answer to prevent, and it answers as today. An internal type beside a public one does decline, as `sole_type_referenced` already does. No new cause is needed.
- Risk: `contested` could cost real answers where a package carries an internal copy of a public type, as older packages do for some BCL types. The corpus manifests and the whole-project gate are the check, and both need .NET.
- Risk: Overload arguments keep their own check in `overload.rs`. It catches two public types of one path and a dropped type, but not an internal type listed first, nor a type compiled to that name under another source name. That is the same kind of wrong answer and isn't fixed here. File it when `contested` lands.
- Risk: `tfm-plural` costs a consumer every assembly answer when a project it references has a doubted plural, even if the restored framework is right. The grid pins that cost, and the whole-project gate shows whether real code pays it.
- Risk: `tfm-plural` makes the `.fsproj` buffer's diagnostics read the outer build, where they read a wrong inner build today. Both are wrong, and 1233 is the fix. Don't fix it inside this stage.
- Risk: Between `compile-verdict` and `compile-private` the raw flag is still public but no longer says that an inner build was discarded. A new reader added in that gap would be wrong and nothing would stop it, so do the two back to back.
- Risk: Most stages can be written and first tested on a machine without .NET. The preserving ones are proved only by manifests whose sweeps need .NET, so run those sweeps before relying on a stage as preserving.
- Risk: `env-missing` and `compile-private` each edit 25 to 31 files, mostly tests. Do each in one sitting. `env-missing` and `contested` also share `assembly_env.rs`, in different functions.
- Risk: The inventory's reasons are prose that no test can check. A wrong `decline` or `held` label would hide the kind of bug 1121 is about, so a reviewer should read the `raw` and `decline` rows rather than skim them.
- Risk: `compile-verdict` leaves the "no specific cause was recorded" message alone on purpose. The new verdict carries the cause, so 1180 becomes a small follow-up.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. sema tests: a type two assemblies declare must not depend on reference order

Stage collide-types of the plan for issue [1121](https://github.com/WoofWare/borzoi/issues/1121). Size M; tests only, pinning what we answer today.

**Claim.** For each way inference reaches a non-generic type by path, what it publishes is pinned under both reference orders of two assemblies that declare the path. The table is closed. Doors: a property's type, a method's return type, an inherited property's type, a member whose type is an IL primitive, an annotation, a static call, a literal receiver, a sealed check, an equality constraint. Competitors: none, public in both, internal in the first and public in the second, a type compiled to that name under another source name, and a module of that name. Cells that are wrong or order-dependent today go in a table named as known wrong.

**First test.** Unit test module in `crates/sema/src/infer/`, built from hand-made entities with `from_synthetic_assemblies`, so it is pure Rust.

Smallest input: assembly A declares `N.T` with property `P`. Assembly B declares its own `N.T` with property `P`, and a class `N.Holder` whose property `Item` has type `[B]N.T`. The source is `let f (h: N.Holder) = h.Item.P`.

Today, with A listed first, `P` is recorded on A's `T`: `type_ref_to_ty` drops the assembly, and `lookup_type_if_certain` takes the first entry. FCS binds B's, because a signature names its type through its own assembly. I inferred that from FCS's design and from `resolve_base`, which already checks the assembly name. The stage `contested` confirms it with FCS.

The property that needs no oracle: swapping A and B must not change any member or type inference publishes. For the literal door the path is `System.String` and the source is `"hi".Length`.

**Done when.** The table runs with `cargo test -p borzoi-sema --lib colliding_types`. Each wrong cell is listed with what it publishes under each order, and a cell that stops being wrong fails until its row is removed. No product file changes except the `mod` line.

**Files.** `crates/sema/src/infer/colliding_types_tests.rs`, `crates/sema/src/infer/mod.rs`

**Suites.** borzoi-sema

## 2. sema: a path that more than one type could mean names no type

Stage contested of the plan for issue [1121](https://github.com/WoofWare/borzoi/issues/1121). Size M; changes behaviour.

**Claim.** `lookup_type_if_certain` answers only where exactly one non-generic, non-module type is filed under the name, as its compiled or its source name, and the two names are the same. Accessibility doesn't matter: an internal type of the same path makes it decline, which is the rule `sole_type_referenced` already uses, and a path whose only type is internal answers as today. Covers its four callers in `infer/` (`call_regime`, `wake_member`, the sealed check, the equality constraint) and `sole_type_referenced`. All of them already decline on `None`.

Not claimed: that two values of same-path types are kept apart when unified, since `Ty` carries only the path; that an unread reference declares no such type, which inference's seal on what it publishes handles as now; and overload arguments, which have their own check.

**First test.** Remove the row for `h.Item.P` from `collide-types`. It fails, because the member recorded today is A's; after the change nothing is recorded under either order.

Then confirm with FCS in `infer_assembly_values_diff`, which needs .NET. Add `type HolderA = { Item: Thing }` to the `COLLISION` constant in `module_value_corpus.rs` (the fixture's source is generated from it) and `type HolderB = { Item: Thing }` to the twin's `Library.fs`. Check `let l (h: Collision.HolderA) = h.Item.P` and the same for `HolderB`. FCS types them `string` and `int`. Whichever assembly is listed first, one of the two is wrong today. Both must decline.

`TypeIndex::il_or_source_named` already files each type under both names, so the check is one probe and needs no new index. Skip modules and generic types in what it returns.

**Done when.** The known-wrong table is empty, the cells with no competitor still answer, and a module of the same name no longer changes the answer. `infer_corpus_diff` and `overload_corpus_commits` do not move, and the whole-project gate (`tools/ci/project-corpus-gate.sh`) loses no answer. If one does, stop and look at the type. A facade counted as a declaration is a bug in the check. An internal copy of a public type is a real cost to report, not a reason to pick the public one without an FCS row.

**Files.** `crates/sema/src/assembly_env.rs`, `crates/sema/src/infer/members.rs`, `crates/sema/src/infer/colliding_types_tests.rs`, `crates/sema/tests/all/common/module_value_corpus.rs`, `crates/sema/tests/fixtures/module_value_twin_env/Library.fs`, `crates/sema/tests/all/infer_assembly_values_diff.rs`

**Deletes.**

- The known-wrong rows of `collide-types`
- The separate one-type check in `sole_type_referenced`, which the lookup now makes

**Suites.** borzoi-sema, borzoi-corpus-diff

## 3. lsp: member completion offers nothing for a receiver type it cannot place

Stage completion of the plan for issue [1121](https://github.com/WoofWare/borzoi/issues/1121). Size S; changes behaviour.

**Claim.** Completion after a dot lists a type's members only where `lookup_type_if_certain` answers. It offers nothing where the receiver's namespace dropped a type or where more than one type could have the path. Covers non-generic named receivers, the only kind completion serves. Not claimed: anything about an unread reference. The receivers left there are mostly literals, whose type FCS takes from the core library, so today's answer is right and stays.

**First test.** A new unit test module in `completion.rs` on `members_of`, pure Rust, with a hand-made env. Smallest input: receiver type `N.T`, held by the env with a method `M`, in an env where namespace `N` dropped a type. Today it returns `["M"]`, because it reads the raw index. FCS reads the dropped type too and may be listing that one's members, so the only answer we can stand behind is none (inferred, as for every drop).

Add a row where two assemblies declare `N.T`, a control where nothing is missing, and a control where a reference is unread and the receiver is `System.String`: that one still lists its members. Get the receiver's `Ty` by inferring a one-line file against the env, since the LSP can't make one. Mark the drop with whichever of `mark_namespace_dropped_type` and `with_missing` the branch has. `lookup_type_if_certain` becomes public for this.

**Done when.** The four rows pass and every existing test in `handlers_completion.rs` passes unchanged. `lookup_type` has no caller in `crates/lsp/src` outside tests.

**Files.** `crates/lsp/src/handlers/completion.rs`, `crates/sema/src/assembly_env.rs`

**Suites.** borzoi
