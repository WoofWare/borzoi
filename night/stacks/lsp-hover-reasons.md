# What hover says when it can't answer, and how much it infers when it can

Stack `lsp-hover-reasons`. Branch: `claude/night/lsp-hover-reasons`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** #1723, #1598 and #1612 all edit DefinitionUnavailable::in_env or the enum of reasons it reads, and #1612's rule excludes the reason #1598 adds. #1598 and #1476 both edit infer_project_reusing_with_reuse in crates/sema: one takes the repeated-module rule out of the loop, the other bounds the loop. #1605 and #1633 tighten the hover tests over the result.

**Watch out for:**

- sema-env-gaps, stages 10 and 12: reword the IncompleteAssemblies and ReferencesNotBuilt sentences, and add an arm to in_env for a file analysed alone. #1723, #1598 and #1612 change other arms of the same two functions, so expect a small merge; don't touch those two sentences or the SingleFile and Signature cases. #1584 and #1611 are left out because they reword the same sentences.
- sema-inference-free-models, stages 9, 10 and 19: add resolutions and DefKinds that hover.rs, definition.rs, definition_availability.rs and hover_served_exhaustive.rs must handle. Those are new match arms, not changes to the functions' logic.
- Tooling ticket #1645 edits the withheld-types constants in hover.rs that #1633 tests.
- lsp-confirmed-values, stages 9 and 10: rewrite EnvEntry and CachedParses in semantic.rs. CachedInference is separate.

## 1. The hover for a shadowable type names every possible source

Issue: [1723](https://github.com/WoofWare/borzoi/issues/1723). Size S. Value: wrong answer real code.

**Claim.** The hover sentence for every Deferred(ShadowableType) decline, under every shortfall including none, names the possible sources of a competing type (one of the project's references, an opened module, another declaration in the project) and does not put the decline down to an `open` alone. ShadowableByUnresolvedReferences is deleted, since ShadowableType's own sentence then covers it.

**First test.** In definition_availability.rs's tests: for each shortfall (None, Unread, NotBuilt, UnreadAndNotBuilt and every Declined), DefinitionUnavailable { reason: ShadowableType, analysis: Project }.in_env(shortfall).explain() must mention a reference as a possible source. Smallest failing input: shortfall None, which today says only that the name could be shadowed by an `open` the analyzer can't see through. Pure Rust, no reference tool. Then add end-to-end rows to declined_reference_answers.rs's two-file `namespace Shapes` project: a C# reference left unread, an F# reference with no output, both together, and a complete env where a referenced assembly declares the namespace.

**Files.** `crates/lsp/src/handlers/definition_availability.rs`, `crates/lsp/tests/all/declined_reference_answers.rs`

**Suites.** borzoi

**Note.** ShadowableByUnresolvedReferences' sentence as it stands would be untrue where the competitor is another declaration in the project (EarlierTypeNameReused, EarlierTypeOutsideNamespace), so the new sentence needs that third source. Update the REASONS array, its exhaustive match and in_env's docs. The end-to-end rows need a reference-pack System.Runtime.dll; BORZOI_SYSTEM_RUNTIME_DLL can point at one. For the complete-env row, put the two files in a namespace System.Runtime.dll itself declares.

**What the first reader found on 1723.** An earlier file's type declined with EarlierTypeNamespaceShared is recorded as plain ShadowableType. Its hover blames an `open` the analyzer can't see through, under every shortfall but Declined, even in a file with no `open`. The issue accepts one sentence that is true of both causes, and that needs only the LSP's text. Root cause: crates/lsp/src/handlers/definition_availability.rs::UnavailableReason::sentence gives ShadowableType a cause (an opaque `open`) that is only one of the DeclineCauses sema records under that reason. in_env corrects it for the Declined shortfall only. Reusing ShadowableByUnresolvedReferences' sentence as it stands would still be untrue for EarlierTypeNameReused and EarlierTypeOutsideNamespace, where the competitor is another declaration in the project; both also arrive as ShadowableType, so the sentence needs that third source. 1778 may later let the hover name the exact contributor; this fix only deletes a variant and rewords a sentence, so nothing is wasted. Update the REASONS array and its exhaustive match, and in_env's docs. The end-to-end rows need a reference-pack System.Runtime.dll (BORZOI_SYSTEM_RUNTIME_DLL is enough). For the complete-env row, an easy choice is to put the two files in a namespace System.Runtime.dll itself declares, rather than build an assembly that declares `Shapes`. Do it before 1612, on the same branch.
- crates/sema/src/resolve/types.rs:3230 if self.assemblies.identities_incomplete() || !self.assemblies_provably_lack_module_path(namespace)
- crates/sema/src/resolve/types.rs:3233 return decline(DeclineCause::EarlierTypeNamespaceShared);
- crates/lsp/src/handlers/definition_availability.rs:228 "This type name could be shadowed by an `open` the analyzer can't see through
- crates/lsp/src/handlers/definition_availability.rs:126 (ShadowableType, Some(ReferenceShortfall::Declined(_))) => ShadowableByUnresolvedReferences
- crates/lsp/tests/all/declined_reference_answers.rs:182 assert!(!hover.contains("could be shadowed by an `open`"))

## 2. A file repeating an earlier module's name answers nothing, and hover says why

Issue: [1598](https://github.com/WoofWare/borzoi/issues/1598). Size M. Value: wrong answer contrived.

**Claim.** At every cursor of an implementation file whose qualified name repeats an earlier implementation's in the same project, go-to-definition gives nothing. Hover on an identifier gives an explanation that names the earlier file with the same module name, whatever the project's references are short of. No other file's answers change.

**First test.** In crates/lsp/tests/all/handlers_definition.rs. A plain `<Project>` (no Sdk) compiles First.fs and Second.fs, both `module Twin\n\nlet f x = x\n`. Go-to-definition at the last `x` of Second.fs returns the parameter today; it must return None. In handlers_hover.rs, hover at the same cursor is None today; it must be a `No definition available` explanation naming First.fs. Controls: the same cursor in First.fs still answers in both handlers. FCS reports FS0239 and no symbol in Second.fs (stated in the issue, not run).

**Files.** `crates/sema/src/infer_project.rs`, `crates/lsp/src/semantic.rs`, `crates/lsp/src/handlers/definition.rs`, `crates/lsp/src/handlers/hover.rs`, `crates/lsp/src/handlers/definition_availability.rs`, `crates/lsp/tests/all/handlers_definition.rs`, `crates/lsp/tests/all/handlers_hover.rs`, `crates/lsp/tests/all/project_file_answers.rs`

**Suites.** borzoi, borzoi-sema

**Note.** Share one `repeats an earlier implementation` function between infer_project and the LSP, and compute it from the parses' qualified names, so go-to-definition doesn't start paying for inference. The issue leaves open whether either handler should answer; the ruling that a decline is always correct decides it. A reason that names a file can't be a `&'static str`, so carry the file beside the reason and keep sentence() as it is. FCS rejects such a file whole whatever the references hold, so in_env must leave this reason and its analysis alone under every shortfall, Declined included: no note about restoring or building may follow it. Test that; #1612 relies on it. Then make `a_repeated_implementation_is_described_nowhere` hold both handlers at every cursor (it runs `dotnet restore`). Find-references and semantic tokens answer in such a file too and are outside the claim: list them in your last message.

**What the first reader found on 1598.** In a file whose module identity repeats an earlier implementation's, go-to-definition still answers from the resolver while hover is silent with no reason. FCS rejects that file whole and has no symbol in it. The repository's contract (when we commit to an answer, the reference must agree) and the ruling that a decline is always correct settle the issue's open question: both decline, and hover says why. Root cause: crates/lsp/src/handlers/definition.rs::fold_definition serves the resolver's record without asking whether FCS checks the file. The fact is computed only inside crates/sema/src/infer_project.rs, so neither handler can name it as a cause. The issue leaves open whether either handler should answer. I read the contract as deciding it; if the maintainer would rather keep navigation while a copied file is mid-edit, the opposite fix is for hover to describe the resolver's record without a type. Share one `repeats an earlier implementation` function between infer_project and the LSP rather than writing the rule twice, and compute it from the parses' qualified names so that go-to-definition does not start paying for inference. Then make `a_repeated_implementation_is_described_nowhere` hold both handlers at every cursor (it runs `dotnet restore`). Find-references and semantic tokens also answer from the resolver in such a file; they are outside this claim, so file them separately or extend the claim deliberately.
- crates/lsp/src/handlers/hover.rs:335 `let inferred = inference.inferred_file()?;`, so hover describes nothing in such a file
- crates/lsp/src/handlers/definition.rs:301 `ResolverVerdict::Served(_, res) => (res, Arc::clone(resolution.env()))`: go-to-definition answers without asking inference
- crates/sema/src/infer_project.rs:586 `repeats: is_impl && !implementations.insert(files[idx].qnof.text())`, the rule for a repeated identity
- crates/lsp/tests/all/project_file_answers.rs:571 `fn a_repeated_implementation_is_described_nowhere()` pins only hover
- crates/lsp/src/handlers/definition_availability.rs:293 a `Resolution::Local(_)` classifies as navigable, so hover has no explanation to show

## 3. A hover infers no file after its own

Issue: [1476](https://github.com/WoofWare/borzoi/issues/1476). Size M. Value: performance.

**Claim.** A request that needs inference for Compile item k, and misses the inference cache, infers at most items 0..=k, however deep the cached resolution is. Its answers equal a cold fold's. This covers every caller of inferred_prefix_watched. The resolution cache keeps its depth, and signature pairing is still derived from the whole Compile list.

**First test.** In crates/lsp/tests/all/handlers_hover.rs, beside the test that asserts 'hover on file 1 folds the [0, 1] prefix, not file 2', on its three-file project, which needs no reference DLL. First call references::handle on `bar` in B.fs, which resolves all three items and infers none. Then hover `foo` in B.fs and assert cached_resolved_len == Some(3) and cached_inferred_len == Some(2). By reading the code, today's cached_inferred_len is Some(3). The hover text must stay `foo : int`. This is a work count, so no reference tool is involved.

**Files.** `crates/sema/src/infer_project.rs`, `crates/lsp/src/semantic.rs`, `crates/sema/tests/all/infer_incremental_diff.rs`, `crates/lsp/tests/all/handlers_hover.rs`

**Suites.** borzoi-sema, borzoi

**Note.** The trap: storing a shallow inference over a deeper one makes the next deep request infer the same suffix again, which the rulings forbid. Keep the deeper fold as a separate reuse base, as the resolver does with keep_deeper and prev_resolved. Don't graft the old suffix onto a new shallow fold: shared_prefix compares by pointer, so a suffix inferred before a type-changing edit would be served as current. The assertion that a fresh inference covers the whole resolved prefix becomes 'covers at least want'. Extend infer_incremental_diff with a random horizon, comparing with the cold fold's prefix, and include an edit before the horizon, one after it, and a .fsi/.fs pair whose implementation lies past it.

**What the first reader found on 1476.** inferred_prefix_watched computes the requested depth only to test the cache. On a miss it passes the whole cached resolution to infer_project, which infers every file in it, so a hover on an early file after a find-references infers the whole project. No foundation rewrites this: #1784's six records do not include CachedInference. Root cause: crates/lsp/src/semantic.rs::SemanticState::inferred_prefix_watched passes `resolved` whole instead of its first `want` files, and crates/sema/src/infer_project.rs::infer_project_reusing_with_reuse has no horizon parameter, so it always folds resolved.files() to the end. Main trap: storing a shallow inference over a deeper one makes the next deep request infer the unchanged suffix again, which ruling 9 forbids. The resolver avoids this by keeping its deepest same-env fold as a separate reuse base (`keep_deeper` / `prev_resolved` in semantic.rs). Do the same for inference: serve the shallow fold, and keep the deeper one as the base. Do not graft the old suffix onto a new shallow fold: shared_prefix compares resolved files by pointer only, so a suffix inferred before a type-changing edit would be served as current. The assertion that a fresh inference covers the whole resolved prefix must become 'covers at least want'. PrefixInference::covered already guards reads past the horizon. Extend infer_incremental_diff's a_shallower_prev_is_extended and its generated scripts with a random horizon, comparing each result with the cold fold's prefix. Include an edit before the horizon, an edit after it, and a .fsi/.fs pair whose implementation lies past it. An in-flight session is changing other caches in semantic.rs, so expect textual conflicts.
- crates/lsp/src/semantic.rs:2123 'let want = up_to_index.saturating_add(1).min(resolved.len());'
- crates/lsp/src/semantic.rs:2147 'infer_project_reusing_with_reuse(files, resolved, env, prev)'
- crates/lsp/src/semantic.rs:2149 'None => (borzoi_sema::infer_project(files, resolved, env), Vec::new())'
- crates/lsp/src/semantic.rs:2167 'inferred.inference.covered(), inferred.prefix.resolved.len(), "a fresh inference of the resolved prefix"'
- crates/sema/src/infer_project.rs:578 'for (idx, rf) in resolved.files().iter().enumerate()'
- crates/lsp/src/handlers/references.rs 'semantic.resolved_prefix_and_env_watched(&project, usize::MAX, workspace, docs, watch)?'

## 4. A decline that an unbuilt reference could be behind mentions building it

Issue: [1612](https://github.com/WoofWare/borzoi/issues/1612). Size M. Value: missing answer.

**Claim.** In a file analysed with its project, where the env's shortfall is exactly ReferenceShortfall::NotBuilt, a `No definition available` hover whose reason a missing assembly could be behind says that a referenced project has no built output and that building it may give the answer. That is every reason except the repeated-module one #1598 adds, since FCS rejects that file whatever the references are. The reason's own sentence stays in front of the note. An IncompleteAssemblies decline keeps today's ReferencesNotBuilt text with no second note. All other shortfalls, SingleFile and Signature are unchanged.

**First test.** In definition_availability.rs's tests, extend only_an_incomplete_env_short_of_a_build_is_explained_as_unbuilt, or add a sibling over REASONS. Smallest input: DefinitionUnavailable { reason: QualifiedAccess, analysis: Project }.in_env(Some(ReferenceShortfall::NotBuilt)).explain(). Today it gives only the qualified-access sentence; it must also say a referenced project has no built output and to build it. Control: the repeated-module reason under NotBuilt gets no build note. Pure Rust, no reference tool. Then make unbuilt_reference_answers pin the unbuilt hover text on its declined rows, which needs a real dotnet.

**Files.** `crates/lsp/src/handlers/definition_availability.rs`, `crates/lsp/tests/all/unbuilt_reference_answers.rs`, `crates/lsp/tests/manifests/unbuilt_reference_answers.txt`

**Suites.** borzoi

**Note.** This departs from the issue's done-when, and the commit must say so. The issue wants no hint on a name the built state declines too; here such a name keeps its own sentence and gets the hedged note as well. Telling the two apart needs sema to name the contributor that could not tell, which waits for #1778. Title the commit 'part of #1612', don't close the issue, and tell your reviewer about the departure. Do it the way Declined is done: a new Analysis variant that adds a note. Decide which reasons get it with an exhaustive match, so a new reason has to choose. Say `may`, not `will`: nobody has read the missing assembly. Leave the wording of the IncompleteAssemblies and ReferencesNotBuilt sentences alone, because sema-env-gaps rewords both. unbuilt_reference_answers.rs asserts the exact text for the motivating head, which must stay. If there is no .NET, commit the unit test and say the manifest is unconfirmed.

**What the first reader found on 1612.** DefinitionUnavailable::in_env changes the text for an unbuilt reference only when the reason is IncompleteAssemblies. `int`, `string`, `m.Name` and `s.Length` in the same workspace keep a sentence that never mentions building, though the manifest shows the built state answers them. Root cause: crates/lsp/src/handlers/definition_availability.rs::DefinitionUnavailable::in_env maps NotBuilt for one reason only. The Declined shortfall is already handled for every reason, by moving Analysis::Project to a variant that adds a note; NotBuilt has no such variant. This is my reading of the done-when, and why confidence is medium. The issue suggests deciding for each DeferredReason whether a complete env would have answered. That can't be decided in general, because nobody has read the missing assembly. A hedged note added after the reason's own sentence is true in both cases, keeps that sentence for names the built state declines too, and is what #1732 did for Declined. Say `may`, not `will`. If the maintainer wants the note absent on names the built state also declines, that needs sema to name the contributor that could not tell, which is 1778. Don't read DeclineSite for this: `int` declines before the seal, so its site need not say IncompleteAssemblies, and member tails often have no site. unbuilt_reference_answers.rs:724 asserts the exact text for the motivating head (ReferencesNotBuilt with Analysis::Project), which must stay. Put it on one branch with 1723 and 1584: all three edit the same enum and sentences. The grader runs a real dotnet restore and build.
- crates/lsp/src/handlers/definition_availability.rs:123 (UnavailableReason::IncompleteAssemblies, Some(ReferenceShortfall::NotBuilt)) =>
- crates/lsp/src/handlers/definition_availability.rs:129 (reason, _) => reason,
- crates/lsp/tests/manifests/unbuilt_reference_answers.txt:46 name at 11:20-11:23 "int" declined unbuilt: deferred: ShadowableType
- crates/lsp/tests/manifests/unbuilt_reference_answers.txt:74 name at 9:39-9:45 "Length" declined unbuilt: deferred: QualifiedAccess built: member System.String.Length
- crates/lsp/src/handlers/definition_availability.rs:132 Declined already becomes Analysis::WithoutReferences whatever the reason (#1732)

## 5. The hover oracle checks a binder's type

Issue: [1605](https://github.com/WoofWare/borzoi/issues/1605). Size S. Value: test gap.

**Claim.** At every cursor where hover describes a project binder (Resolution::Local, Item or EarlierFileType), the first line of the hover is exactly the binder's spelling, the type the fold published for it as Ty::render_fsharp renders it (no type where the fold published none), and its kind. This covers every cursor of the FIXTURES table and of project_file_answers' fixture. No product code changes.

**First test.** Tighten hover_served_exhaustive::hover_names_the_served_resolution_at_every_cursor. It should pass on today's product code, so show it can fail with a mutant: in hover.rs::format_def, make the `None` arm render `name : string`. Today that line passes for a parameter inference leaves untyped; afterwards the test must fail. Also run a mutant that gives a typed binder a fixed wrong type. The reference is our own fold (InferredFile::def_type, PrefixInference::item_type), not FCS.

**Files.** `crates/lsp/tests/all/hover_served_exhaustive.rs`, `crates/lsp/tests/all/project_file_answers.rs`

**Suites.** borzoi

**Note.** hover_served_exhaustive needs only a reference-pack System.Runtime.dll (BORZOI_SYSTEM_RUNTIME_DLL); project_file_answers needs a real dotnet. Mirror hover's own lookup: resolved_def_id then inferred.def_type, or item_type(id) for another file's Item; EarlierFileType has no type. Add `typed: bool` to Case::Described and pin both values in REACHED, so the table can't stop reaching one of them unnoticed. If the tightened test fails on unmutated code, that is a real hover bug: report it, don't loosen the check. Restore the mutant from a copy and confirm by grep that it had been applied.

**What the first reader found on 1605.** `names` in the hover oracle still accepts a binder's signature line with any type in it, or none. A hover that shows a wrong type for a binder therefore passes both graders that call `judge`. Root cause: crates/lsp/tests/all/hover_served_exhaustive.rs::names checks a prefix and a suffix of the signature line and never looks the type up. FileFolds carries `inferred` for the cursor's own file, but no way to ask PrefixInference::item_type for an earlier file's value. The fixture projects are stubs, so hover_served_exhaustive needs only a real reference-pack System.Runtime.dll. ensure_system_runtime_dll takes its path from BORZOI_SYSTEM_RUNTIME_DLL, so a machine with that one file and no SDK can run it. project_file_answers needs a real dotnet. Mirror hover's lookup: resolved_def_id(res) then inferred.def_type; else, for Item(id) the file does not own, item_type(id).ok(); EarlierFileType has none. Add `typed: bool` to Case::Described for binder kinds and pin both values in REACHED, so a fixture table that stops reaching typed or untyped binders fails; if no fixture has one of the two for a kind, let REACHED record what is reached. Fixtures hold no backticks, so a single-backtick code span is exact there. If the tightened test fails on unmutated code, that is a real hover bug: report it, do not loosen the check. Restore the mutant from a copy and confirm by grep that it was applied.
- crates/lsp/tests/all/hover_served_exhaustive.rs:199 line == format!("`{spelling}` — {kind}")
- crates/lsp/tests/all/hover_served_exhaustive.rs:200 || (line.starts_with(&format!("`{spelling} : ")) && line.ends_with(...))
- crates/lsp/src/handlers/hover.rs:357-366 ty = inferred.def_type(def) or, for an earlier file's item, inference().item_type(id).ok()
- crates/lsp/src/handlers/hover.rs:1186 fn format_def(env, name, kind, ty: Option<&Ty>)
- crates/lsp/tests/all/project_file_answers.rs:374 let (case, stray) = judge(&folds, byte, hover.as_ref());

## 6. Each reason for withholding a member's types is tied to its paragraph

Issue: [1633](https://github.com/WoofWare/borzoi/issues/1633). Size S. Value: test gap.

**Claim.** Test only. member_hover_label writes, for each of the three reasons it withholds a member's types (a measure may be erased, argument groups unknown, target type parameters unknown), the paragraph that names that reason and neither of the other two, and shows no type in the head.

**First test.** In crates/lsp/tests/all/handlers_hover.rs, build three hand-made entities with one member each, put them in AssemblyEnv::from_entities, and call member_hover_label. (1) member_measures Unknowable and a one-parameter method: the body must contain `drops units of measure`. (2) member_measures NotFSharp, method M(a: int, b: int) with arg_groups Unknowable: `group into curried arguments`. (3) A module's static extension method with generic parameters t and u and Augmentation::Certain { target_typars: None }: `type parameters are its own`. Each body holds exactly one `Types not shown:` and only its own phrase. It passes today; every pairwise swap of the constants in the match must fail it.

**Files.** `crates/lsp/tests/all/handlers_hover.rs`

**Suites.** borzoi

**Note.** Assert the literal phrases, not the product's constants: tooling ticket #1645 makes those constants public, and a test that used them would compare a constant with itself. crates/assembly/tests/all/display_member.rs has builders to copy (entity, method, sig, param). Other tests in handlers_hover.rs need a built FSharp.Core, so run the new one by name on a machine with no .NET. sema-env-gaps renames from_entities to from_complete_entities; its search and replace will catch the new call.

**What the first reader found on 1633.** member_hover_label maps the three withholding reasons to three paragraphs, and no file under crates/lsp/tests mentions any of them, so a swapped mapping passes the LSP's tests. The corpus-diff test checks only copies of the paragraphs, not which reason writes which. Root cause: crates/lsp/src/handlers/hover.rs::member_hover_label's match from Withheld to paragraph is untested. The code is right today. Best done on one branch with 1645, which asks borzoi to expose the paragraphs (or the reason) so corpus-diff's assembly_withheld stops matching copies. If both are done, still assert the literal phrases here, or the test compares a constant with itself. Entity and MethodLike have many fields and no Default; display_member.rs has builders to copy (entity, method, sig, param). Other tests in handlers_hover.rs need a built FSharp.Core, so filter to the new test by name on a machine with no .NET.
- crates/lsp/src/handlers/hover.rs:910 Withheld::Measures => TYPES_WITHHELD,
- crates/lsp/src/handlers/hover.rs:911 Withheld::Signature(SignatureUnknown::ArgGroupsUnknown) => GROUPS_WITHHELD,
- crates/lsp/src/handlers/hover.rs:912 Withheld::Signature(SignatureUnknown::TargetTyparsUnknown) => TYPARS_WITHHELD,
- rg 'not shown' crates/lsp/tests: only the inheritdoc text in handlers_hover_xml_doc.rs
- crates/corpus-diff/src/handler_diff/hover_type.rs:883 Nothing checks the copies against the hover's constants
