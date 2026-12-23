# Fix what the review found in `sema-signature-fold`

Stack `fix-sema-signature-fold`. Branch: `claude/night/fix-sema-signature-fold`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-signature-fold.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-signature-fold` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-signature-fold
    git switch -c claude/night/fix-sema-signature-fold FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-signature-fold`, so the coordinator knows you have finished.

## 1. The FCS rows named as this rule's oracle never reach the changed function

R3: a test checks less than it claims. In `189d7c813`, at `docs/fsi-signature-restriction-plan.md:679`.

**What goes wrong.** Take the fix out (restore the old `has_access_token(defn.syntax())` skip) and run sig_namespace_fold_diff. The `internal_type`, `internal_repr`, `rqa_internal` and `known_attributes_internal_repr` rows give the same answers as with the fix, because each row's type sits directly under `namespace N`, and a namespace-direct type never enters `collect_sig_container_exports`. The commit message says these rows "grade these shapes against FCS certain-implies-exact and pass with the new commits", and the plan doc lists three of them as the FCS oracle for the rule. They grade none of the three container shapes in the claim. The real FCS grader is the new `internal_signature_type_cases_agree_with_fcs`, which the plan doc does not name. That test has no RequireQualifiedAccess row and no `public` row, so `[<RequireQualifiedAccess>] type internal U` inside a module has no FCS check, though the message credits `rqa_internal` with one.

**Evidence.** crates/sema/tests/all/sig_namespace_fold_diff.rs: `grade_cell` builds `format!("namespace N\n\n{}", shape.sig)`, and the four rows' `sig` texts are bare `type ...` declarations with no module. crates/sema/src/resolve.rs: `sig_type_access_project_visible` is called only at line 1120, inside `collect_sig_container_exports`. That function is called only for a NamedModule (1254), a namespace-direct NestedModule (1292) and an Anon fragment (1426). The namespace arm's `SigDecl::Types` case says "No case here gets an identity" and calls neither function. The five fixtures in `internal_signature_type_cases_agree_with_fcs` are a repr-internal union, a `type internal` enum, a namespace-module union, a headerless union and a namesake-module union.

**Suggested fix.** In the plan doc, replace the three sig_namespace_fold_diff row names with `internal_signature_type_cases_agree_with_fcs`. Drop the matching sentence from the commit message, and say there that RQA and `public` are checked only against the un-annotated twin.

**Second reader.** Confirmed by tracing. `grade_cell` wraps every row's text as `namespace N\n\n<sig>`, and the internal_type, internal_repr, rqa_internal and known_attributes_internal_repr rows are bare `type` declarations with no module. In `signature_surface`, the DeclaredNamespace arm's `SigDecl::Types` case only pushes screen names ("No case here gets an identity"). `sig_type_access_project_visible` has one caller, `collect_sig_container_exports`, which is reached only for a named module, a namespace-direct nested module or a headerless fragment. So these rows give the same answers with the fix removed. Even so, the commit message credits the four rows as FCS grading these shapes, and the plan doc names three of them as the rule's FCS-graded oracle. The test that does grade the rule, `internal_signature_type_cases_agree_with_fcs`, is not named in the plan doc. It has no RequireQualifiedAccess fixture and no `public` fixture; the matrix test covers those only against our own un-annotated twin. Mitigation: a real FCS check exists for the main shapes, so the defect is the false oracle claim plus the missing RQA and `public` FCS rows. The ticket's own notes suggested the wrong rows, but the commit repeats the claim as fact.

## 2. The corpus case the commit cites (WoofWare.Incremental's Cutoff.fsi) is namespace-direct, so the change does not affect it

R3: a test checks less than it claims. In `189d7c813`, at `crates/sema/tests/all/resolve_signature_exports.rs:337`.

**What goes wrong.** Input: WoofWare.Incremental at the pinned f6b8fdf7. Cutoff.fsi is `namespace WoofWare.Incremental`, then `[<NoEquality ; NoComparison>] type Cutoff<'a> = internal | Always | Never ...`, then a sibling `module Cutoff`. The union is directly in the namespace, so its cases still get no identity, and ForAnalyzer.fs:30-35 (`WoofWare.Incremental.Cutoff.Always` and the rest) stay deferred exactly as before. DotUserInfo.fsi, behind Node.fs:60, has the same shape. The commit message says project_corpus.txt "should move only from deferral to match (ForAnalyzer.fs:30-35, perhaps Node.fs:60) when the ticket lands", but those lines will not move. The doc comment on `internal_union_beside_its_namesake_module_commits` says it tests `Cutoff.fsi`'s shape, but its fixture puts a non-generic, attribute-free union inside `module Col`. Whoever lands this will expect a manifest diff that does not come, and may take the corpus case as fixed.

**Evidence.** `git show f6b8fdf7:WoofWare.Incremental/Cutoff.fsi` and `.../DotUserInfo.fsi` both open with `namespace WoofWare.Incremental` and declare the `internal` union before any module. In all of that commit's .fsi files, the only access keywords on types are Cutoff.fsi:7, DotUserInfo.fsi:3 and :10, and Expert.fsi:11 and :17, all namespace-direct. In crates/sema/src/resolve.rs the DeclaredNamespace arm of `signature_surface` handles `SigDecl::Types` with "No case here gets an identity" and pushes no export. The plan doc says the same: "None gets an identity: a namespace-direct case's bare reach turns on attributes, collisions...". The test's fixture is `module Col\n\ntype Cutoff =\n{repr_access}    | Always ...`.

**Suggested fix.** Delete "(WoofWare.Incremental's `Cutoff.fsi`)" from the test's doc comment. In the commit message, replace the project_corpus.txt paragraph with a statement that no pinned corpus line moves, and add namespace-direct unions and enums to the list of what #151 leaves deferred.

**Second reader.** Confirmed at the pinned revision (nix/project-corpus.json pins f6b8fdf7). Cutoff.fsi is `namespace WoofWare.Incremental`, then a namespace-direct attributed generic `type Cutoff<'a> = internal | Always ...`, then `module Cutoff`. DotUserInfo.fsi is also namespace-direct. The namespace arm of `signature_surface` pushes no export for `SigDecl::Types`, and the commit does not touch that arm. So the manifest lines ForAnalyzer.fs:30-35 (`signature_screened@pre_walk`) and Node.fs:60 (`signature_screened@enclosing_namespace`) stay deferred. The commit message's prediction that they move to match when the ticket lands is therefore wrong. The doc comment on `internal_union_beside_its_namesake_module_commits` names Cutoff.fsi as the shape under test, but the fixture puts a non-generic union inside `module Col`, which takes a different code path. The finding is about the false claim, not the decline itself, which is sound. The prediction came from the ticket, but the code disproves it.

## 3. Comment says a signature-only edit is the only way ExtensionNames moves alone, but the census manifest shows otherwise

R4: tidiness. In `79e8bc3af`, at `crates/sema/tests/all/common/directed_script.rs:118`.

**What goes wrong.** The comment above the three new scripts reads: "A signature edited while its implementation stays put ... is the only way these three fields move alone: the generator renders every signature from its implementation." For ExtensionNames this is false. The edit-script generator adds and renames extension members in ordinary implementation files, and it already kills that field without any script. A field left out of the comparison can only be killed when it is the one field that differs, so ExtensionNames does move alone in generated projects.

**Evidence.** crates/sema/tests/manifests/fold_field_census.txt: `ExtensionNames\tkilled by resolve_incremental_diff, resolve_incremental_diff[signature_only_extension_swapped_with_a_label], ...`. fold_field_census.rs says a bare `resolve_incremental_diff` means "a kill at one of its seeds", that is, by the generator. common/edit_script.rs has edits commented "Add an extension member" and "Rename an extension member". The commit message itself says the script's kill sits "beside the generator's kill".

**Suggested fix.** Limit the sentence to UnplacedTypePlaces and UnplacedTypes, or drop "is the only way these three fields move alone" and say only that the generator cannot produce a signature that disagrees with its implementation.

**Second reader.** Confirmed. The comment says a signature edited while its implementation stays put is "the only way these three fields move alone". The census manifest lists ExtensionNames as killed by bare `resolve_incremental_diff`, which fold_field_census.rs defines as a kill at a generator seed; that kill was there before this commit. A seed kill needs a step where the contribution agrees on every compared field except ExtensionNames, because otherwise the later file is rebuilt and nothing goes stale. The generator renders every signature from its implementation, so that kill cannot come from a signature that disagrees with its implementation. edit_script.rs has edits that add, rename and remove extension members in implementations. The sentence is true only of UnplacedTypePlaces and UnplacedTypes, which survived before the scripts. The commit message itself mentions "the generator's kill" for ExtensionNames. Only the comment is wrong; the scripts and the manifest are fine.

## 4. `has_access_token` is left as dead code behind `#[allow(dead_code)]`, with a doc that is now false

R4: tidiness. In `189d7c813`, at `crates/sema/src/resolve.rs:687`.

**What goes wrong.** After this commit nothing calls `has_access_token`. Its doc still says it "Gates the *type* surface" and that repr-level accessibility is "a later Stage-3 slice", which contradicts `sig_type_access_project_visible` directly below it. The `allow` reason says it is kept "for deciding which signature types to place (#1783)", but the #1783 branch as it stands does not use it for that. Merging this puts an unused function with a wrong description on main.

**Evidence.** At the branch head, `grep has_access_token crates/sema/src` finds only the definition. `git grep has_access_token refs/night/sema-qualifiers` finds the definition and the original call at resolve.rs:1080, which is the call this commit replaces, and no new use. The commit message admits that the doc "is stale until then".

**Suggested fix.** Delete `has_access_token` and its `#[allow(dead_code)]`. If #1783 needs a check like it later, that change can add one.

**Second reader.** Confirmed. At the branch head the only occurrence of `has_access_token` in crates/sema/src is its definition, under `#[allow(dead_code)]`. Its doc still says it "Gates the *type* surface" and that repr-level accessibility is a later slice, but the gate is now `sig_type_access_project_visible` just below it, which handles `internal` and `public` on representations. Best defence: the ticket's note told the author to leave the function as it is because another session might use it that night, and the commit message openly says it is unused and its doc is stale. That explains the choice but is not a maintainer ruling, and the expected use did not appear: refs/night/sema-qualifiers and its three wip refs hold only the definition and the original call that this commit replaces. As it would land, it is an unused function with a false description, against the repo's rules that comments describe current state and dead code is deleted. No behaviour is affected.

