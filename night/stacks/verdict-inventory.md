# Every lookup that can be incomplete is listed, and unread ones go

Stack `verdict-inventory`. Branch: `claude/night/verdict-inventory`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**This stack starts somewhere else.** It follows two finished stacks. Start from the tip of one and add the other: `git fetch origin claude/night/lsp-served-frameworks claude/night/sema-contested-types`, `git switch -c claude/night/verdict-inventory origin/claude/night/lsp-served-frameworks`, then cherry-pick the commits of `claude/night/sema-contested-types`.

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

## 1. lsp tests: a written reason for every lookup sema and msbuild publish as Option or bool

Stage inventory of the plan for issue [1121](https://github.com/WoofWare/borzoi/issues/1121). Size M; tests only, pinning what we answer today.

**Claim.** Every function on the listed types that returns `Option` or `bool`, and every public field of `ParsedProject`, has a row giving its class and reason; a new one without a row fails. Listed types: `AssemblyEnv`, `ExistenceSet`, `ExtensionView`, `ResolvedFile`, `ResolvedProject`, `InferredFile`, `InferredProject`, `ParsedProject`, `PropertyReads`, `ForeignDefinitions` (inherent impls, `pub` and `pub(crate)`, outermost return type only).

Classes: `held` (about an entity the caller already holds), `may` (true means "may be", false is proof), `decline` (`None` or false is only ever "no answer"), `raw` (says nothing about what was not read; the reason names the issue that converts it). Nothing is claimed about whether a reason is right.

**First test.** New group `published_facts` in the LSP's test binary, pure Rust. It reads the two crates' sources with `syn`, which is already a workspace dependency (cst's and sema's tests use it); add it to the LSP's dev-dependencies.

Smallest input: a source string whose `impl AssemblyEnv` gains `pub fn f(&self) -> Option<u8>`. Today nothing in the repo notices. The scan must return `AssemblyEnv::f` as having no row. There is no reference tool: the reference is the source itself.

Write the rows as a sorted table in the test's own source, with the class as an enum. Regenerating can't approve a function that way, and no manifest or merge driver is needed. Expect about 130 functions, 87 of them on `AssemblyEnv`.

**Done when.** The filtered group passes. A removed row, a row for something that no longer exists, and an added function each fail. `lookup_type`, `lookup_type_at`, `has_namespace` and the other raw index reads are `raw`: those read under `crates/sema/src/resolve/` name 1778. The fields 1112 still has to convert are `raw` and name 1112. The overload matcher's reads say what its own check covers and what it doesn't.

**Files.** `crates/lsp/tests/all/published_facts.rs`, `crates/lsp/tests/all/main.rs`, `crates/lsp/Cargo.toml`, `Cargo.lock`

**Suites.** borzoi

## 2. sema: a public method nothing in the product reads is gone or test-only

Stage unread-sema of the plan for issue [1121](https://github.com/WoofWare/borzoi/issues/1121). Size M; deletes code.

**Claim.** Every `pub` method taking `&self` on `AssemblyEnv`, `ResolvedFile`, `ResolvedProject`, `InferredFile` and `InferredProject` is named in a product source file, or exists only under `test-support`, or has a written exception; a new one that isn't fails. Product means the `src` of sema and the LSP, without `cfg(test)` code or `test_support`; corpus-diff is test-only. Readers are matched by name, so a common name may hide an unread method, and the module docs say so. Nothing is claimed about msbuild's facts, or about which facts a differential grades.

**First test.** Same group as `inventory`, pure Rust. Smallest input: a source string that adds `pub fn unread(&self) -> Vec<u8>` to `ResolvedFile`, with no caller. Nothing fails today; the scan must name it.

On the real tree, delete the four methods above. Tests that read `static_member` match `static_lookup`, and those that read `instance_data_member_ty` take the type from `instance_data_member`; a test whose only subject is a deleted method goes with it.

Put these under `any(test, feature = "test-support")`: `AssemblyEnv::{instance_method, member_display_name}`, `ResolvedFile::{decline_site, committed_resolution_at, is_or_pattern_alias, field_label_on_unknown_receiver, in_opaque_region, classification_at}` and `InferredFile::{type_at, member_resolution_at}`.

Write exceptions for `may_apply` and `must_apply`, whose docs the matcher's own docs link to throughout, and for `deepest_expression_walk`. If gating an accessor leaves its field unread in the product build, write an exception instead of gating the walk.

Search doc comments as well as calls before each change: `resolve/assembly.rs` and `infer/mod.rs` mention deleted methods, and a link to a gated one fails the featureless doc run.

**Done when.** The scan passes on the real tree and fails on the added method. The featureless clippy and doc pair for sema passes. No manifest moves. `crates/sema/AGENTS.md` says that a new public method needs a product reader in the same change.

**Files.** `crates/lsp/tests/all/published_facts.rs`, `crates/sema/src/assembly_env.rs`, `crates/sema/src/infer/mod.rs`, `crates/sema/src/resolve/model.rs`, `crates/sema/src/resolve/assembly.rs`, `crates/sema/tests/all/assembly_env.rs`, `crates/sema/tests/all/resolve_assembly.rs`, `crates/sema/AGENTS.md`

**Deletes.**

- `AssemblyEnv::static_member`
- `AssemblyEnv::instance_data_member_ty`
- `AssemblyEnv::is_require_qualified_access`
- `AssemblyEnv::declares_type_at_any_arity` (its keyed twin, which the resolver calls, stays)

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff
