# Fix what the review found in `sema-unread-references`

Stack `fix-sema-unread-references`. Branch: `claude/night/fix-sema-unread-references`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-unread-references.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-unread-references` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-unread-references
    git switch -c claude/night/fix-sema-unread-references FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-unread-references`, so the coordinator knows you have finished.

## 1. Hover on an in-file name inside the file's own computation expression now says no definition binds it

R1: wrong on realistic code. In `25462892f`, at `crates/lsp/src/handlers/definition_availability.rs:232`.

**What goes wrong.** Orphan buffer:

type B() = member _.Return(x: int) = x
let b = B()
let y = 1
let r = b { return y }

Hover on `y` in the last line. Before this commit the env claimed to be complete, so the builder had a known, empty set of custom operations, and hover described the file's `y`. Now `y` declines, which is fine. The reason shown is not: "This name isn't bound by any definition, `open`, or `AutoOpen` this analyzer models yet", although `let y = 1` is the line above and FCS binds it. The message claims only the new `OpenedOverUnread` text for opened-over names and doesn't mention this. `async { return y }` in an orphan already got the same false sentence, because no FSharp.Core is read there. This commit extends it to builders the file declares itself. The message counts 2870 withdrawn names inside computation expressions.

**Evidence.** From reading the code; I did not run it.
- `single_file_env` (handlers/mod.rs:42) calls `mark_extension_surface_unknowable`.
- `AssemblyEnv::extension_custom_operations` then sets `out.unlisted = true`, and `builder_custom_operations` returns `CeOps::Unknown` on `assembly.unlisted`.
- `enter_computation_expression` pushes a `ScopeEntry::contributor_mark` for every identifier in the braces. That entry's resolution is `Resolution::Deferred(DeferredReason::UnboundName)` (resolve/state.rs:282).
- `classify` maps that to `UnavailableReason::UnboundName`, whose sentence is at lines 232-236. `in_env` rewrites only `IncompleteAssemblies` for a file analysed alone.
- The commit's own comment in handlers_references.rs confirms that names in a file-declared builder's expression now decline in an orphan.

**Suggested fix.** Reword the `UnboundName` sentence so it doesn't assert that no definition binds the name, for example "The analyzer can't tell which definition this name refers to; it may come from ...". No new reason or plumbing is needed.

**Second reader.** I traced it and found no guard. `single_file_env` calls `mark_extension_surface_unknowable`, so `extension_custom_operations` sets `unlisted` and `builder_custom_operations` returns `CeOps::Unknown`, even for a builder the file declares. `enter_computation_expression` then marks every identifier in the braces. `resolve_name_use` finds that mark in the innermost frame and records `Deferred(UnboundName)`. `withheld` only changes a resolution that names the file's own declaration, so it leaves the deferral alone. `classify` gives `UnboundName`, and `in_env` rewrites only `IncompleteAssemblies` for a file analysed alone. So hover on `y` says no definition the analyzer models binds it, although `let y = 1` does. `single_file_hover` can't describe `y` first, because the use no longer resolves to a def. Before the commit it did resolve: the old orphan `query` tests asserted a use inside a file-declared builder's braces. The decline itself is correct. The complaint is the false reason, and the triage counts issue 1723, also an untrue hover cause, as a wrong answer. The same false sentence already appeared for `async { ... }` in an orphan, so this commit widens an existing defect. Rewording the sentence is enough.

## 2. A module-level deconstruction under a withheld head still interns and commits its argument as a binder

R2: wrong on contrived input. In `c644704b8`, at `crates/sema/src/resolve/bindings.rs:204`.

**What goes wrong.** The reference holding `Ns` is unread. In it, `[<AutoOpen>] module Vals = let (|Foo|_|) (d: int) (x: int) = if x = d then Some () else None`.

The file is:
```
module P
type Shape =
    | Foo of int
    | Bar
open Ns
let x = 3
let (Foo x) = 3
let probe = x
```
This is legal F#: FS0025 is only a warning, and `x` is bound once. FCS resolves `Foo` to `Ns`'s partial active pattern. That pattern takes one parameter and returns unit, so the `x` in `Foo x` is an expression naming `let x = 3`, and `probe` binds `let x = 3`.

Borzoi withholds the head `Foo` and marks the argument undecided. `prepare_binding` then skips the undecided check because `x` is a module value the deconstruction exports. It interns the pattern's `x` as an Item, records that range as its own definition, and resolves `x` in `probe` to the pattern's `x`. It should decline both.

The commit message says "the arguments under an applied pattern head it withdraws are undecided, not binders". That holds for `match`, lambda, parameter and local-`let` patterns, but not here. The wrong answer predates the commit. What the commit gets wrong is claiming to have removed it.

**Evidence.** I read this from the code and did not run it.

- `crates/sema/src/resolve/types.rs`, the applied single-segment arm of `resolve_pat_types`: `let behind = self.withheld(res).is_some(); undecided = behind || ...`, then `mark_undecided_pattern_args(p)`.
- `crates/sema/src/resolve/bindings.rs:196-206`: `exported` is true for `PatternName::Binder(def)` when `matches!(def.kind, DefKind::Value { .. }) && !def.provisional`. The check is `(!exported).then(|| self.undecided_pattern_name(&pat_name)).flatten()`, so an exported name is never asked. It goes on to `self.intern(def)`, `self.out.items.push(..)` and `self.record(range, res)`.
- The comment there justifies the exemption with "FCS binds it whenever the head resolves, so it is committed as before". `Expect::ExportedGap` in `crates/sema/tests/all/unresolved_pattern_heads.rs` adds "so the gap is confined to code that does not compile". Both hold for the unresolvable qualified heads they were written for. Neither holds for a withheld single-segment head, which can resolve to a parameterised active pattern in code that compiles.
- FCS, `CheckExpressions.fs`, `TcPatLongIdentActivePatternCase`: `elif paramCount = args.Length then if canOmit retTy then args, SynPat.Const(SynConst.Unit, m)`. Every argument is then a parameter expression.
- No row covers this. The applied-head rows in `unread_reference_rows.rs` (`applied_case_before_open`, `applied_active_pattern_before_open`) use only a `match` clause.

**Suggested fix.** Narrow the claim. Say in the commit message, and in the `bindings.rs` and `ExportedGap` comments, that a module value exported by a deconstruction under a withheld head is still committed, and that this can be wrong in code that compiles. Add one extra row, `let (Foo x) = ...` at module level after `open Ns`, pinned as a known wrong answer, and list it with the other left-out cases to be filed.

**Second reader.** I could not refute this. I traced it by reading and ran nothing.

Borzoi's side:
- `let (Foo x) = 3` has a `Pat::Paren` head, so `resolve_let_head_pat_types` sends it to `resolve_pat_types`.
- In the applied single-segment arm, `withheld(res)` is Some for the file's own `Foo`, because `open Ns` follows it and a reference is unread. So `undecided` is set, the active-pattern split is skipped, and `mark_undecided_pattern_args` records `x`. If the head committed to nothing instead, `x` would not be marked and would still be interned.
- `binders.rs` descends through the Paren to `LetNested`, so `x` is a non-provisional `DefKind::Value`.
- `prepare_binding` therefore computes `exported = true` and never calls `undecided_pattern_name`. It interns `x`, pushes an `ExportedItem`, records the range as an Item and adds a scope entry.
- `record` does not stop the use in `probe`. The pattern's `x` is declared after the `open`, so `opened_over` is false and `withheld` returns None. `probe` commits to the pattern's `x`.

FCS's side:
- `NormalizeBindingPattern` only treats a direct LongIdent as a definition, so the parenthesised head is checked as a pattern.
- In `TcPatLongIdentActivePatternCase`, a partial pattern `int -> int -> unit option` has paramCount 1, equal to args.Length, and `canOmit` holds. All the arguments become expressions and the result pattern is `()`.
- So `x` is a use of `let x = 3`, nothing is rebound, and `probe` names the outer `x`. The program compiles with only an incomplete-match warning.

What it breaks:
- The commit message says the arguments under an applied head it withdraws are "undecided, not binders". That is false for a module-level deconstruction.
- The comment in `bindings.rs` and the `ExportedGap` doc justify the exemption by saying FCS binds the name whenever the head resolves, or that the gap is confined to code that does not compile. Neither holds for a withheld single-segment head.
- The commit's left-out list names only earlier-file names and an undeclared `Foo`. No table row covers this form: every applied-head row uses a `match` clause.
- The maintainer's ruling counts a wrong answer on contrived input as a bug, and no ruling puts this case out of scope.

Two limits. The wrong answer predates the commit. The commit's headline claim, about uses committing to declarations before an `open`, is not itself violated; the secondary claim about pattern arguments is. The input is contrived, needing an unread parameterised unit-returning partial pattern that shares a name with a local case and is used in a module-level `let`, so R2 is right. A table row for `let (Foo x) = 3`, graded against FCS with the DLL present, would confirm it.

## 3. `project_file_answers` is cited as holding the new claim, but its find-references check passes with the fix removed, and also if the handler always answers nothing

R3: a test checks less than it claims. In `f5be92f38`, at `crates/lsp/tests/all/project_file_answers.rs:438`.

**What goes wrong.** 1. Put `return Ok(None)` back in place of `return nothing("none")` in `project_references`. `a_project_files_answers_are_its_folds_records` still passes, because the fixture has no cursor where the folds serve nothing and the single-file analysis answers.
2. Make `references::handle` return `Some(vec![])` for every implementation file. The test still passes, because `references_strays` only inspects locations that were returned, and nothing asserts that any were.

Yet the module's headline claim now says find-references "answer[s] what those folds serve at that cursor". The rewritten comment in references_served_target_exhaustive.rs (lines 37-39) says of the unserved bytes it skips that "`project_file_answers` holds that".

**Evidence.** - `references_strays` returns `locations.iter().map(..)` when nothing is committed and `locations.iter().filter_map(..)` otherwise, so an empty answer never gives a stray.
- `answer.references` is read only at line 423. `a_project_files_answers_are_its_folds_records` asserts reached cases for `definition` and `hover`, and none for references. unbuilt_reference_answers.rs never compares the field.
- The commit message says it itself: "#1601 found no cursor of this fixture where it went wrong, so the new handlers_references test is the one that tells the change apart."
- references_served_target_exhaustive.rs skips the unserved bytes: `let Some((range, res)) = served(file, byte) else { continue; };`.

**Suggested fix.** Narrow the two comments. In references_served_target_exhaustive.rs, cite `handlers_references::a_served_implementation_file_declines_where_its_folds_serve_nothing` instead. In project_file_answers.rs, say that find-references gives no location the folds don't serve, rather than that it answers what they serve.

**Second reader.** I could not refute this. `references_strays` only turns returned locations into strays, so an empty answer at every cursor passes. `a_project_files_answers_are_its_folds_records` asserts reached cases for hover and definition but nothing for references. Yet the module's headline claim says find-references "answer[s] what those folds serve at that cursor". The later paragraph describes the narrower check, but the headline is not narrowed. The commit message itself says no cursor of this fixture goes wrong without the fix, so the test does not tell the fix from its absence. Despite that, references_served_target_exhaustive.rs cites this group as holding the empty answer at unserved bytes. The test that does hold it is `handlers_references::a_served_implementation_file_declines_where_its_folds_serve_nothing`. One detail in the report is loose: unbuilt_reference_answers.rs does run `verdicts`, so it applies the same stray check. That check is equally blind to missing answers, so the finding stands.

## 4. The property that claims agreement with the single-file definition handler resolves against an env that handler no longer uses

R3: a test checks less than it claims. In `25462892f`, at `crates/lsp/src/handlers/definition_availability.rs:429`.

**What goes wrong.** `agrees_with_single_file_definition` is documented as "Agreement with the single-file go-to-definition handler". Its `resolve` helper still uses `AssemblyEnv::default()`, while `single_file_definition` now uses `single_file_env()`. Under the default env no snippet can produce `Deferred(IncompleteAssemblies)`, and no snippet has an `open` after a declaration it later uses. If `classify` returned `None` for that reason, so that a declined name got no explanation, this property and `classify_tracks_the_resolution_taxonomy` would both still pass. The new example test in handlers_hover.rs would catch that particular break, so the gap is in what the property claims.

**Evidence.** - Lines 422-432: `fn resolve(src)` passes `&AssemblyEnv::default()`.
- The doc above line 532 names the handler and says "under the default, assembly-less env".
- definition.rs:754 passes `&super::single_file_env()`.
- `SNIPPETS` (line 449) has one `open`, in "module M\nopen System\nlet c = Console\n", which precedes every declaration.

**Suggested fix.** Make the helper resolve against `crate::handlers::single_file_env()` and add the `sqrt` program to `SNIPPETS`. Or drop the handler from the doc comment.

**Second reader.** The test's `resolve` helper still passes `AssemblyEnv::default()`, while `single_file_definition` now passes `single_file_env()`. The doc comment still claims agreement with that handler. Under the default env `identities_incomplete()` is false, so `withheld` never gives `IncompleteAssemblies`. No snippet has an `open` after a declaration it later uses either. So the property never exercises the state the handler now runs in. The missing arm is covered elsewhere: `definition_availability_incomplete.rs` pins `IncompleteAssemblies` from `classify`, and the new hover test covers the orphan case. The gap is therefore only in what this property claims, and it is small.

## 5. project_corpus.txt keeps four IlFormatting.fs `referenced-differently` rows that this change removes, so the exact whole-project gate fails

R4: tidiness. In `f5be92f38`, at `crates/corpus-diff/manifests/project_corpus.txt:11342`.

**What goes wrong.** Run `bash tools/ci/project-corpus-gate.sh` (CI's `corpus-diff` job) at this commit. The four rows `IlFormatting.fs:156:11-34 "InternalCall"` and `IlFormatting.fs:160:11-37 "RuntimeProvided"` (`handlers plain references last` and `middle`, value `referenced-differently expected served-project`, lines 11342, 11343, 11351, 11352) are in the manifest, but the run will no longer produce them. It should produce no row there, because `referenced expected served-project` is the consistent outcome and isn't listed. The commit message says only that these rows "may go too". Reading the grader and the pinned source shows that they do. I haven't run the gate.

**Evidence.** - handler_diff.rs `run_copy` grades an answer `ReferencedDifferently` only when it differs from the first non-empty answer for the same FCS symbol (`same_as_first_answer`). It skips empty answers (`if locations.is_empty() || same_as_first_answer(..)`). Targets run in Compile order.
- In the pinned corpus (revision 4a076c83), Domain.fsproj compiles MethodInfo.fs at line 40 and IlFormatting.fs at line 50.
- Outside IlFormatting.fs, every graded use of `MethodBody.InternalCall` and `MethodBody.RuntimeProvided` is a `project-deferral unrecorded qualifier_arity_namesake` row: Assembly.fs:821-834, MethodInfo.fs:231-245, 998, 1011 and 1035, TypeConcretisation.fs:1118-1120.
- So the earlier, different answer could only be MethodInfo.fs's single-file one, at 243:11-34 and 1035:25-51. Those are the rows this commit deletes, because the handler now answers `[]` there.
- What is left is IlFormatting.fs's own project answer. It is the same at `middle` and `last`, so it becomes the first answer and is consistent.
- `git show 0aa2427e8` added the MethodInfo.fs `referenced` rows and these four IlFormatting.fs rows together, which fits the same cause.
- docs/continuous-measurements.md, "Exact manifests": the check fails on any difference, in either direction.

**Suggested fix.** Delete lines 11342, 11343, 11351 and 11352 as well, replace "may go too" in the message, and run the whole-project gate before merging to confirm that all ten rows go.

**Second reader.** I could not refute this. `run_copy` keeps one `references_by_symbol` map per copy and visits targets in Compile order. It marks `ReferencedDifferently` only against an earlier non-empty answer for the same symbol. In the PawPrint.Domain project files I found on disk, MethodInfo.fs compiles before Assembly.fs and IlFormatting.fs. Any non-empty references answer at a `declined-project` record is always listed in the manifest. For `InternalCall` and `RuntimeProvided`, the only such rows were MethodInfo.fs 243:11-34 and 1035:25-51, which this commit deletes because the handler now returns no locations there. No other use of these two cases has a references row, and all graded uses outside IlFormatting.fs are deferrals. So IlFormatting.fs's own project answer becomes the first one. It is the same at `middle` and `last`, because the target and scan are the same, so the outcome is `referenced expected served-project`, which is never listed. Commit 0aa2427e8 added both groups of rows together, which fits this cause. The four rows are therefore stale and the exact gate fails on them. The commit message only says they "may go too" and that the gate was not run. A run of the `corpus-diff` gate on WoofWare.PawPrint.Domain would confirm it.

## 6. Rewritten comment says hover and go-to-definition fall back to the single-file analysis where the folds serve nothing; for an implementation file they don't

R4: tidiness. In `f5be92f38`, at `crates/lsp/tests/all/references_served_target_exhaustive.rs:37`.

**What goes wrong.** Take a cursor in a project's implementation file where the folds serve nothing, such as `PInvoke` in `Body.PInvoke` in this commit's own new test. The comment says that there "hover and go-to-definition fall back to the cursor's file resolved alone". In fact neither does: go-to-definition answers nothing, and hover answers from the project's folds or explains the decline. The commit's claim, and the docs it adds in references.rs and handler_diff.rs, rely on those two handlers not falling back.

**Evidence.** - hover.rs:111: `Some(prefix) if prefix.serves_implementation() => project_hover(..)`. `single_file_hover` runs only for `Some(_) | None`, which is a signature item or no project. `project_unavailable` likewise returns `InProject` for an implementation file.
- definition.rs:260-261: `None if located.file().file.as_impl().is_none() => NotServed, answer => Served(answer)`, and `Served(None)` becomes `Ready(None)` with no fallback.
- The sentence was already out of date before this commit ("every handler falls back"). This commit rewrote it and kept the false half.

**Suggested fix.** Cut the sentence to what this group does, for example: "A byte the project serves nothing at is not graded."

**Second reader.** I could not refute this. In hover.rs, `Some(prefix) if prefix.serves_implementation()` goes to `project_hover`. If that describes nothing, `project_unavailable` returns `InProject(..)` for an implementation file, so `single_file_hover` and `single_file_unavailable` are never reached. In definition.rs, `project_definition` returns `NotServed` for an empty fold answer only when the item is not an implementation file. Otherwise it returns `Served(None)`, which becomes `Ready(None)` with no fallback. So where the folds serve nothing in an implementation file, neither handler falls back to the file resolved alone. The rewritten sentence says both do, without limiting that to signature items. It contradicts the comments this same commit writes in references.rs and handler_diff.rs. Only a comment is wrong; no behaviour is affected.

## 7. The find-references corpus sweep has completeness floors on the orphan path, and was neither re-run nor mentioned

R4: tidiness. In `25462892f`, at `crates/lsp/tests/all/handlers_references_corpus_diff.rs:86`.

**What goes wrong.** After merge, stats.yml runs `every_reported_corpus_reference_is_the_cursor_symbol_according_to_fcs` on main. It opens each file as `inmemory:///...fs`, so every query goes through `single_file_references`, which this commit makes decline more. The latest recorded run (e9e1c718b, on origin/stats-data) has 631 use locations against a floor of 600, 1539 exact against 1500, and 908 of 1370 answered (662 permille) against 650. The commit's own counts withdraw about 17,465 names (5982 + 2870 + 8613). Scaling the resolution sweep's 22,712 matched in-file uses by its stride of 13 gives about 295,000, so roughly 6% go. That would cost about 37 of the 631 uses, and the margin is 31. This is an estimate, not a measurement: the sweep takes at most four targets per file, so the real loss could fall on either side of the floor. If a floor breaks, the `measure` job fails, its later census steps don't run, and `persist` is skipped, so main records no measurements until someone fixes it.

**Evidence.** - Floors at lines 80 and 86-88: `MIN_ANSWERED_PERMILLE = 650`, `MIN_EXACT_LOCATIONS = 1_500`, `MIN_USE_LOCATIONS = 600`, asserted at the end of the ignored test.
- `compare_file` builds an `inmemory:///borzoi-references-corpus/{ordinal}.fs` URI and calls `references::handle`.
- stats.yml runs this test by name, and `persist` has `if: !cancelled() && needs.measure.result == 'success'`.
- tools/ci/corpus-sweeps.sh doesn't list the sweep, so pull request CI won't show a break.
- The message's "Tests run" and "not run" lists don't mention it, and the floors are unchanged at the head of the branch.

**Suggested fix.** Run that one sweep before landing. If a floor breaks, re-measure the constants and their doc comment, and give this commit as the cause. Otherwise say in the message that it wasn't run.

**Second reader.** The facts check out. `compare_file` uses an `inmemory:` URI, so every query reaches `single_file_references`, which now declines more. The floors are unchanged: 600 uses, 1500 exact, 650 permille. The e9e1c718b observation on origin/stats-data has 631 uses, 1539 exact and 908 of 1370 answered. stats.yml runs this test by name on main, and `persist` needs `measure` to succeed. The commit message never mentions the sweep. Whether a floor breaks can't be settled by reading. The queries sit on declarations, which mostly still answer, so the use floor (margin 31) and the exact floor (margin 39) are the ones at risk, more than the answered ratio. Running `handlers_references_corpus_diff::` with `--ignored` at stride 13 on this commit would settle it.

## 8. The two commit messages give different file counts for the same measurement

R4: tidiness. In `25462892f`, at `commit message of 25462892f, against that of 79d615e6f`.

**What goes wrong.** 25462892f says the loss was "measured by the previous commit over dotnet/fsharp at 142fe4e6 (5599 files)". That previous commit says "4961 of its 5610 `.fs` files parse cleanly and were analysed" at the same corpus commit. Both quote the same withdrawal counts (5982, 576, 2870, 4583, 341), so at least one denominator is wrong. The figure that matters to a reader, 4961 files analysed, is missing from the later message.

**Evidence.** `git show 79d615e6f`: "dotnet/fsharp at 142fe4e6a0b1cbef6f8e18e473e03b9137644cc0 (4961 of its 5610 `.fs` files parse cleanly and were analysed; none panicked)". `git show 25462892f`: "over dotnet/fsharp at 142fe4e6 (5599 files)".

**Suggested fix.** Replace "(5599 files)" with "(4961 files analysed)", or delete the parenthesis.

**Second reader.** 79d615e6f says 4961 of 5610 `.fs` files were analysed. 25462892f says 5599 files for the same measurement, with the same withdrawal counts and the same corpus commit. `git ls-tree` of dotnet/fsharp at 142fe4e6 lists 5610 `.fs` files, so 5599 is the wrong figure. It is also not the number analysed, which was 4961. It is only a commit-message error.

