# Which build of a project is served, and what the user is told about it

Stack `lsp-served-build`. Branch: `claude/night/lsp-served-build`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** #1233 and #763 both change evaluate_buffer and serve_chosen_tfm in fsproj_diagnostics.rs. #1233, #1234 and #1180 are one subject: what may be said when the evaluation in hand is not the build a consumer gets. #1180 and #1212 both concern the deferral message, one its text and the other how often it is computed.

**Watch out for:**

- verdict-lookups, stage 7: deletes workspace.rs::discarded_inner_build and changes how project_deferral.rs reads the Compile axis. It leaves the discarded-build message to #1180. Keep #1180 to outer_build_cause and the places that call it.
- verdict-lookups, stages 8 and 11: change tfm_policy::tfm_choice, which #1233's shared function calls. Take the TfmChoice as an argument and don't edit tfm_policy.rs.
- lsp-confirmed-values, stages 6, 7 and 10: rewrite project_graph_impl, buffer_reads and fold_outcome. #1234 edits resolve_node_uncached only; #1212 calls fold_outcome and doesn't change it.
- msbuild-no-possible-rejection, stages 8 and 13, and msbuild tickets #1025, #1034, #1162 and #1199: edit diagnostic rendering in fsproj_diagnostics.rs and project_deferral.rs, which are other functions.
- lsp-project-refs edits render_inexact_reference in project_deferral.rs; #1180 doesn't touch it. lsp-parse-inputs edits withheld_notice in server.rs and DecidedSymbols in workspace.rs, which are separate from this stack's functions.

## 1. The .fsproj buffer reports no reference that only the outer build has

Issue: [1233](https://github.com/WoofWare/borzoi/issues/1233). Size M. Value: wrong answer contrived.

**Claim.** The .fsproj buffer path and the workspace decide which build an evaluation is served as through one pure function that returns ServedBuild. Where that is Discarded, the buffer's missing-project diagnostic names no reference.

**First test.** In crates/lsp/tests/all/served_reference_grid.rs, make `a_missing_project_is_reported_only_where_the_verdict_holds_it` loop over STATES instead of the three listed, which adds State::InnerBuildDiscarded. Its existing witness has TreatAsLocalProperty="TargetFramework", TargetFrameworks net8.0;net10.0, and a reference to ../Missing/Missing.fsproj only where TargetFramework is empty. Today the buffer reports 'referenced project does not exist: …/Missing.fsproj'. No inner build has that reference, so nothing should be reported. That is read from the conditions, not from a run of MSBuild.

**Files.** `crates/lsp/src/workspace.rs`, `crates/lsp/src/fsproj_diagnostics.rs`, `crates/lsp/tests/all/served_reference_grid.rs`

**Suites.** borzoi

**Note.** The pure function can take the TfmChoice, whether the caller supplied a TargetFramework global, and the outcome of the seeded pass; each caller keeps its own parsing. Return ServedBuild and leave ServedEvaluation::discarded and discarded_inner_build as they are, because verdict-lookups deletes the second. Add rows for the other discards: a TargetFrameworks the evaluator can't read, an untrusted singular, and a caller-supplied TargetFramework the document may overwrite. The seeded pass that fails to parse can only be tested on the pure function. Leave the buffer's other diagnostics about pass 1 alone.

**What the first reader found on 1233.** serve_chosen_tfm returns a bare ParsedProject and falls back to pass 1 with nothing to say so in every case the workspace marks as discarded, and buffer_evaluation hard-codes both served-build facts to false. The missing-project warning therefore still fires on a reference that only the outer build has. Root cause: crates/lsp/src/fsproj_diagnostics.rs::serve_chosen_tfm repeats the selection in workspace.rs::select_target_framework but drops its ServedBuild result, so workspace.rs::buffer_evaluation reads a stand-in pass 1 as the build. Do it as two commits: first the shared decision with no behaviour change, then the buffer using ServedBuild::facts.

The pure function can take the TfmChoice, whether the caller supplied a TargetFramework global, and the reseed outcome of the pass or passes. Each caller keeps its own parsing.

Add rows for the other discards: a TargetFrameworks the evaluator can't read, an untrusted singular that may dispatch, and a caller-supplied TargetFramework the document may overwrite. The seeded pass that fails to parse should not be reachable, so test it on the pure function only.

Don't change what the buffer's other diagnostics say about pass 1; the claim is only the reference list.

Update the comments at workspace.rs:404 and served_reference_grid.rs:147.
- crates/lsp/src/fsproj_diagnostics.rs:342 'fn serve_chosen_tfm(' returns borzoi_msbuild::ParsedProject
- crates/lsp/src/fsproj_diagnostics.rs:364 'tfm_policy::ReseedOutcome::Overridable => pass1'
- crates/lsp/src/workspace.rs:404 'which records no served-build fact, so it is served with none'
- crates/lsp/src/workspace.rs:411 'not_an_inner_build: false, inner_build_discarded: false'
- crates/lsp/src/fsproj_diagnostics.rs:176 'let references = crate::workspace::buffer_evaluation(&parsed)'
- crates/lsp/tests/all/served_reference_grid.rs:147 '`InnerBuildDiscarded` is a served-build fact the buffer path does not carry (#1233), so it has no row here'

## 2. No cycle is reported through an edge only some frameworks take

Issue: [1234](https://github.com/WoofWare/borzoi/issues/1234). Size S. Value: wrong answer contrived.

**Claim.** A reported project-reference cycle uses only edges that each node takes under every TFM it declares, or under its one TFM where that is pinned. Where a multi-targeted node's edge exists under only some of its declared TFMs, no cycle is reported through it.

**First test.** In crates/lsp/tests/all/served_reference_grid.rs, beside `a_cycle_is_reported_only_along_edges_the_verdicts_hold`. A has TargetFramework netstandard2.0 and references B. B has TargetFrameworks net8.0;netstandard2.0 and references A only under '$(TargetFramework)' == 'net8.0', with ReferenceOutputAssembly="false". Today graph_diagnostics on A reports 'project reference cycle: A.fsproj → B.fsproj → … → A.fsproj'. MSBuild builds B as netstandard2.0 for A, and that build has no reference back, so there is no cycle (inferred from the nearest-framework protocol, not run). A control where B's reference is unconditional must still report the cycle.

**Files.** `crates/lsp/src/workspace.rs`, `crates/lsp/tests/all/served_reference_grid.rs`

**Suites.** borzoi

**Note.** The simplest change is to run resolve_node_uncached's existing intersection for both purposes and let edges_of give each its own edge kinds. Apply it to the entry too. ReferenceOutputAssembly="false" keeps NuGet's own cycle error out of the fixture. Two tests pin the old rule and must change: `unseeded_multi_target_node_keeps_only_tfm_invariant_edges` (its diagnostics half) and `project_graph_seeds_producer_tfms_for_conditional_edges` (its unseeded half). Update the docs on GraphWalkPurpose::DeclaredStructure. Cost: one more evaluation per further TFM per node, only when a .fsproj is opened, changed or pulled.

**What the first reader found on 1234.** The declared-structure walk still serves an unpinned multi-targeted node under its first-declared TFM, and graph_diagnostics finds cycles by plain reachability over those edges. A cycle that no build takes is therefore still reported. The compile-closure walk already has the sound rule, which is to keep only the edges present under every declared TFM, a few lines below. Root cause: crates/lsp/src/workspace.rs::resolve_node_uncached: the DeclaredStructure arm for an unseeded node with more than one declared TFM returns the first-declared evaluation's edges, though the build reaching the node may select another TFM. The issue's example is worded the wrong way round: the false report needs B's back-reference to be under its first-declared TFM only.

ReferenceOutputAssembly="false" keeps NuGet out of the fixture. With an ordinary reference, restore may itself refuse the cycle by project name (NU1108), which would make the fixture's right answer arguable.

Apply the rule to the entry as well: another project may reach back to a TFM of the entry that lacks the forward edge. The simplest change is to run the existing intersection for both purposes and let edges_of give each its own edge kinds.

Two tests pin the old behaviour and must change: `unseeded_multi_target_node_keeps_only_tfm_invariant_edges` (its diagnostics_walk half expects D) and `project_graph_seeds_producer_tfms_for_conditional_edges` (its unseeded half expects D). The docs on GraphWalkPurpose::DeclaredStructure and project_graph_with_producer_tfms describe the old rule too.

Cost: one extra evaluation per further TFM per node, only on .fsproj open, change or pull.
- crates/lsp/src/workspace.rs:2985 'A multi-targeted node with no pinned TFM keeps its historical first-declared evaluation'
- crates/lsp/src/workspace.rs:3343 'GraphWalkPurpose::DeclaredStructure => NodeResult::Resolved { edges: outer_edges'
- crates/lsp/src/workspace.rs:3350 'GraphWalkPurpose::CompileClosure' intersects the edges over every declared TFM
- crates/lsp/src/fsproj_diagnostics.rs:491 'if !reaches(&adjacency, &edge.target, &entry_key)'
- crates/lsp/src/server.rs:2407 'let graph = workspace.project_graph(&path, &reads);' is the only production caller

## 3. A .fsproj buffer reuses the workspace's parsed imports

Issue: [763](https://github.com/WoofWare/borzoi/issues/763). Size S. Value: performance.

**Claim.** Every evaluation behind an open .fsproj buffer's diagnostics (the first pass and the seeded second one) reuses the workspace's parsed import documents. An import whose bytes have not moved since any workspace or buffer evaluation parsed it is not parsed again. The diagnostics and the read set are unchanged.

**First test.** In crates/lsp/src/workspace.rs's unit tests, beside `an_evaluation_run_again_reuses_the_unchanged_imports`. Use `<Project><Import Project="../common.props" /></Project>` on disk and a buffer that differs by a comment, so the graph walk is skipped. Call `ws.project(&project)`, then crate::server::grouped_for_uri twice. ws.documents should report (parsed, reused) == (1, 2); today it reports (1, 0). The counts were read from the code, not run. Also assert that the diagnostics and reads equal those of an evaluation given an empty store, including after common.props is rewritten.

**Files.** `crates/lsp/src/fsproj_diagnostics.rs`, `crates/lsp/src/workspace.rs`, `crates/lsp/src/server.rs`, `crates/lsp/tests/all/served_reference_grid.rs`

**Suites.** borzoi

**Note.** Give buffer_diagnostics a `&RefCell<ImportDocuments>` and add a Workspace method that supplies it. Keep diagnostics_for as the wrapper with an empty store, since dozens of tests call it. Don't route the buffer through Workspace.projects: server::tests::fsproj_sync_does_not_pin_the_project_cache guards that.

**What the first reader found on 763.** The workspace's own evaluations share one ImportDocuments store, but a .fsproj buffer's diagnostics still call the non-reusing entry point. Every evaluation of the buffer, including the second pass for a chosen target framework, therefore parses every import again. No foundation or in-flight branch rewrites this call. Root cause: crates/lsp/src/fsproj_diagnostics.rs::parse_buffer calls borzoi_msbuild::parse_fsproj_with_imports, which starts from an empty ImportDocuments. buffer_diagnostics has no parameter through which Workspace::documents could reach it. The expected counts were read from the code, not run. Simplest shape: give buffer_diagnostics a `&RefCell<ImportDocuments>` and add a Workspace method that supplies it. Keep `diagnostics_for` as the wrapper with an empty store, since dozens of tests call it. parse_fsproj_with_imports_reusing puts the store back on a parse error too, so malformed buffers need no special case. Do not route the buffer through Workspace.projects: server::tests::fsproj_sync_does_not_pin_the_project_cache guards that. Issue 1233 edits serve_chosen_tfm in the same file, so put the two on one branch or expect a small conflict.
- crates/lsp/src/fsproj_diagnostics.rs:299 `parse_fsproj_with_imports(` with a resolver, no documents passed
- crates/lsp/src/fsproj_diagnostics.rs:307 `None => parse_fsproj_with_imports(project, extras, environment, None, ...)`
- crates/lsp/src/workspace.rs:208 `documents: RefCell<ImportDocuments>`
- crates/lsp/src/workspace.rs:4119 `parse_fsproj_with_imports_reusing(` is what the workspace's evaluations call
- crates/lsp/src/server.rs:2375 `fsproj_diagnostics::buffer_diagnostics(` is given only text, path, env and build properties

## 4. Project deferrals are recomputed only when something they read changed

Issue: [1212](https://github.com/WoofWare/borzoi/issues/1212). Size M. Value: performance.

**Claim.** For a project in scope whose evaluation id and fold outcome equal those of its last deferral refresh, a refresh renders no cause, classifies no reference and sends nothing. Any change of evaluation id or fold outcome, and a project coming back into scope, recomputes as today. Every message sent stays the same.

**First test.** In crates/lsp/src/server.rs's unit tests, with a State over Connection::memory() and a project shaped like UNCERTAIN_PROJECT in tests/all/project_deferral_e2e.rs (no Sdk attribute, so no .NET). Open A.fs, refresh twice with nothing changed, and read a counter of deferral computations kept on State. Today the count is 2; it must stay 1. Then rewrite the .fsproj, send the watch event and evaluate again: the count must rise by one. Close and reopen A.fs: the message must be sent again.

**Files.** `crates/lsp/src/server.rs`, `crates/lsp/src/project_deferral.rs`

**Suites.** borzoi

**Note.** Skipping the whole step is exact: with equal inputs, reconcile gives back the record it stored. The key must own the fold outcome (Unknown, Succeeded or the FoldRefusal itself), because a refusal can change file under one evaluation id; compare by reference and clone only on a change. Healthy projects are removed from warned_uncertain_projects, so keep the key in its own map and drop it in forget_projects_out_of_scope. Still call project_evaluation_and_id_as_last_confirmed first, because it evaluates a project that has no cached entry.

**What the first reader found on 1212.** finish_step still calls refresh_project_deferrals after every step, and that recomputes deferrals(evaluation, fold), renders every cause string and clones the record and shown maps for every in-scope project, with no check that anything changed. The evaluation's identity and the fold outcome it depends on are both already in hand there. Root cause: crates/lsp/src/server.rs::refresh_project_deferrals keeps the last record and shown clauses per project (ProjectReport) but not the inputs they were computed from, so it can only find that nothing changed by computing everything again. Skipping the whole step is exact, not only the call to deferrals: with equal inputs, reconcile over the record it stored last time gives that record again (a carried fold verdict is carried again), and shown is unchanged, so nothing is resent. The key must hold an owned fold outcome (Unknown, Succeeded, or the FoldRefusal itself), because a refusal can change file under one evaluation id. Compare it by reference and clone only on a change. Healthy projects are removed from warned_uncertain_projects, so keep the key in its own map or keep a report for them too, and drop it in forget_projects_out_of_scope. Still call project_evaluation_and_id_as_last_confirmed first: it evaluates a project that has no cached entry. The project_deferral_e2e group guards the messages and its fixtures shown here use no Sdk. edit_counts cannot show the gain, since it fails on any deferral toast. This is not one of the six records 1784 unifies, and none of the listed cache branches (1770, 1771, 1768, 1730, 1667, 1277) names this function, though they edit nearby files.
- crates/lsp/src/server.rs:1305 'refresh_project_deferrals(state, conn);' in finish_step
- crates/lsp/src/server.rs:2079 'project_deferral::deferrals(evaluation, fold),' (unconditional, per project)
- crates/lsp/src/project_deferral.rs:331 'fn from_rendered' (takes every cause already rendered to a String)
- crates/lsp/src/project_deferral.rs:210 'fn inexact_references' (classifies every kept reference)
- crates/lsp/src/workspace.rs:512 'no two entries the workspace caches share one' is the id's contract, at CachedEvaluation::id
- crates/lsp/src/semantic.rs:2513 'pub fn fold_outcome'

## 5. A discarded inner build says why

Issue: [1180](https://github.com/WoofWare/borzoi/issues/1180). Size S. Value: missing answer.

**Claim.** Whenever a served verdict is InnerBuildDiscarded, each capability the project loses for that reason states a recorded cause: the TreatAsLocalProperty wording where not_an_inner_build is set, and otherwise a sentence saying that no inner build could be served. Every other message is unchanged.

**First test.** In crates/lsp/src/project_deferral/tests.rs, beside `a_discarded_inner_build_explains_its_fold_decline_too`: certain_project() with items_uncertain set, served with inner_build_discarded: true and not_an_inner_build: false. Today both deferrals (ProjectFold and ProjectReferenceEdges) have Causes::Unrecorded. Each should have one recorded cause that does not mention TreatAsLocalProperty. This is our own message, so there is no reference tool.

**Files.** `crates/lsp/src/project_deferral.rs`, `crates/lsp/src/project_deferral/tests.rs`, `crates/lsp/src/workspace.rs`

**Suites.** borzoi

**Note.** The sentence must be true of every such discard: a TargetFrameworks or TargetFramework that can't be read, and a seeded pass that failed to parse. A discarded pass whose reference list is also Uncertain reads as ReferencesUnknown::Evaluation and would still say no cause was recorded; render the cause there too, or state it as left out. The existing TreatAsLocalProperty string has long runs of spaces in it because its line continuations are missing; fix that in the same commit. workspace.rs is here only for an assertion in workspace::tests::an_unknown_plural_serves_no_outer_build_facts.

**What the first reader found on 1180.** outer_build_cause still renders a cause only when not_an_inner_build is set. A pass discarded for any other reason reaches deferrals with InnerBuildDiscarded and no cause, so both clauses say 'no specific cause was recorded'. The code says so itself and names this issue. Root cause: crates/lsp/src/project_deferral.rs::outer_build_cause reads only not_an_inner_build and ignores DefinesUnknown::InnerBuildDiscarded and ReferencesUnknown::InnerBuildDiscarded, which carry the reason. The wording must be true of every discard without not_an_inner_build: a TargetFrameworks or TargetFramework value that can't be read, and a seeded second pass that failed to parse (workspace.rs, the `None` arm of select_target_framework). Either use one sentence that covers both, or carry tfm_unknown through ServedFacts.

served_defines and served_references put the evaluator's own doubt first, so a discarded pass whose reference list is also Uncertain reads as ReferencesUnknown::Evaluation and would still say no cause was recorded. Either leave that as a stated non-claim or render the cause when either verdict is InnerBuildDiscarded.

The existing TreatAsLocalProperty string has long runs of spaces inside it, because its line continuations are missing (project_deferral.rs:993). Fix that in the same change.

Update the 'Not claimed' comment at project_deferral.rs:639.
- crates/lsp/src/project_deferral.rs:639 'Where the pass is discarded without `not_an_inner_build` (the TFMs could not be read)'
- crates/lsp/src/project_deferral.rs:643 'Rendering it changes the message: #1180.'
- crates/lsp/src/project_deferral.rs:646 'Verdict::Unknown(DefinesUnknown::InnerBuildDiscarded) | Verdict::Certain(_) => &[]'
- crates/lsp/src/project_deferral.rs:988 outer_build_cause matches only 'not_an_inner_build: true'
- crates/lsp/src/workspace.rs:3995 'return ServedEvaluation::discarded(pass1, false, true, None);'
