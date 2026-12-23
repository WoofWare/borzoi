# Fix what the review found in `sema-env-constructor`

Stack `fix-sema-env-constructor`. Branch: `claude/night/fix-sema-env-constructor`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-env-constructor.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-env-constructor` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-env-constructor
    git switch -c claude/night/fix-sema-env-constructor FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-env-constructor`, so the coordinator knows you have finished.

## 1. `no_cut_of_a_cached_projection_decodes` says every field is set, but `existence` and `doc_id_dialect` are `None`

R3: a test checks less than it claims. In `6bf4a1daa`, at `crates/lsp/src/semantic.rs:5490`.

**What goes wrong.** The fixture sets `existence: None` and `doc_id_dialect: None`. Put `#[serde(skip)]` on either field, so that every cache hit reads it as its default. The round-trip assertion still holds, because the skipped field decodes as `None` and the fixture holds `None`. Every cut still fails to decode. `no_field_of_a_cached_projection_has_a_default` passes too, because its text search is only for `serde(default`. The same attribute on any other `Option`, `Vec` or `bool` field does fail the round-trip. So these are the two fields the test doesn't hold, while its doc comment says "Every field is set, so each one's bytes are cut through" and the commit message says it "encodes a projection with every field set, checks it round-trips". No `ExistenceIndex` or `DocIdDialect` value is ever encoded, round-tripped or cut. This is a test gap: the product code is right today, and a `None` in either field only causes declines.

**Evidence.** semantic.rs:5490 `/// default. Every field is set, so each one's bytes are cut through.` In the literal below it: `existence: None,` and `doc_id_dialect: None,`. Both are `Option` fields of the struct: `existence: Option<borzoi_assembly::ExistenceIndex>` and `doc_id_dialect: Option<DocIdDialect>`. The comparison is `assert_eq!(format!("{whole:?}"), format!("{projection:?}"))`.

**Suggested fix.** Set both in the fixture: `doc_id_dialect: Some(DocIdDialect::FSharp)` and `existence: Some(ExistenceIndex { il: vec![], pickle: PickleLayer::NotFSharp, extensions: vec![] })`. Otherwise, narrow the doc comment and the commit message to say these two are absent.

**Second reader.** Confirmed by reading; I could not refute it. The fixture in `no_cut_of_a_cached_projection_decodes` (crates/lsp/src/semantic.rs, about 5493-5511) sets `existence: None` and `doc_id_dialect: None`. Its doc comment says "Every field is set, so each one's bytes are cut through", and the commit message says "with every field set". Both fields are `Option`, so `#[serde(skip)]` on either would encode nothing and decode as `None`. The Debug comparison would still be equal. Every cut would still fail, because the last field, `qualified_names: Some(["lib"])`, needs the final bytes. The sibling source-text test only looks for `serde(default`, so it would pass too. In mitigation, each `None` still writes a one-byte tag that is cut through, so the framing property holds for the value tested, and the product code is right. One sentence of the report goes too far if read globally: the cache tests over real DLLs (such as `a_warm_cache_serves_each_dll_alone_and_together`) do encode and decode real values of these fields. That test's `contents` compares only entities and implicit opens, though, so it does not check them. The test covers less than it says, so R3 is right. Setting both fields to `Some`, or correcting the comment, fixes it.

## 2. `no_field_of_a_cached_projection_has_a_default` doesn't look at the struct's own attributes

R3: a test checks less than it claims. In `6bf4a1daa`, at `crates/lsp/src/semantic.rs:5530`.

**What goes wrong.** Give the struct a `Default` impl and put `#[serde(default)]` on the struct itself, between its derive and `struct ReferencedAssemblyProjection {`. Serde's container attribute gives every field a default, which is what the test's name rules out. The test still passes, because the text it searches starts at the word `struct`, after all the container attributes. Like the deleted field attributes, this one would have no effect under postcard, so the gap is in what the test claims and not a wrong answer.

**Evidence.** `let start = source.find("struct ReferencedAssemblyProjection {")`, then `assert!(!source[start..end].contains(concat!("serde", "(default")))`. The struct's attributes come before that offset: line 63 is `#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]` and line 64 is `struct ReferencedAssemblyProjection {`.

**Suggested fix.** Delete this test. The commit message itself says the attributes it looks for do nothing, and the round-trip and cut test holds the behaviour that matters. To keep it, start the slice at the struct's doc comment (`/// One referenced DLL's projection`).

**Second reader.** Confirmed by reading. The test's slice starts at the text `struct ReferencedAssemblyProjection {` (line 64), so the derive on line 63 and any other container attribute fall outside it. A container-level `#[serde(default)]` (with a `Default` impl) or `#[serde(default = "path")]` gives every field a default, and the assertion would still pass. The test is named `no_field_of_a_cached_projection_has_a_default` and its doc says "the struct's source carries no `serde(default)`", so it can pass while the property it names is false. No other test looks for this. It is also narrower than the ticket's check, `rg 'serde\(default'` over the whole file, which finds only the test's own doc comment today. The consequence is small: the attribute would do nothing under postcard, which errors at end of input, and none is present now. It is a gap in the test only, so R3 is right.

## 3. No test now checks that from_projections records an unread auto-open list or unreadable attribute namespaces

R3: a test checks less than it claims. In `106494109`, at `crates/sema/src/assembly_env.rs:1822`.

**What goes wrong.** Delete `gaps.auto_opens_unread = true;` (line 1823), or the `gaps.unreadable_attribute_namespaces.extend(..)` at 1828-1829. A referenced DLL whose `[<assembly: AutoOpen>]` list the LSP could not read then gives an env whose extension surface claims to be complete. `s.Substring(1)` commits an intrinsic overload past an extension that DLL may auto-open, where it should decline. I found no test that fails under either deletion. 872c47c27's message gives 'not applying an unread auto-open list fails it' as the mutation check for `from_projections_records_the_gaps_the_marks_did`. 106494109 deletes that property as 'stage 2's equivalence property, whose reference is gone' and puts no direct assertion in its place.

**Evidence.** At the head, the only `from_projections` input holding `Verdict::Unknown(AutoOpensUnread)` is in `fold_surface_env` (line 12150). Its consumer, `namespace_fold_surface_memo_agrees_with_the_scan`, compares memo with scan, and neither reads the flag. It otherwise uses the flag only in the `lacks` count, which must be > 0 and which dropped types and `SomeUnread` already satisfy. Every test input to `from_projections` sets `unreadable_attribute_namespaces: Vec::new()` (8634, 8721, 9880, 10042, resolve_assembly.rs, extension_scope.rs, lsp common/mod.rs). The `Gap::UnreadAutoOpens` tests go through `lacking`, which calls `record_gaps` directly and bypasses `from_projections`. The LSP's `a_projection_hands_its_gaps_to_the_constructor` stops at `into_input`. In the LSP, `FakeView::assembly_auto_opens` always returns `Ok(vec![])`.

**Suggested fix.** Add one small unit test that calls `from_projections` with `Every` and one input holding an unread auto-open list, a dropped namespace and an unreadable-attribute namespace. Assert `extension_surface_unknowable`, `!identities_incomplete()`, `namespace_has_dropped_type` and `namespace_has_unreadable_attribute` directly.

**Second reader.** I could not refute it. At the head, the only from_projections call given Verdict::Unknown(AutoOpensUnread) is in fold_surface_env (assembly_env.rs:12150). Its one consumer compares the fold-surface memo with the scan, and neither reads extension_surface_unknowable. The flag otherwise only feeds the `lacking > 0` count, which SomeUnread and dropped types also satisfy. Every hand-written AssemblyProjectionInput in sema and in the LSP's common/mod.rs has an empty unreadable_attribute_namespaces. The Gap::UnreadAutoOpens tests go through `lacking`, which calls record_gaps directly and skips lines 1822-1829. The LSP test a_projection_hands_its_gaps_to_the_constructor stops at into_input. FakeView envs in sema go through from_views, not from_projections. So removing line 1823 or lines 1828-1829 fails no test I can find. 872c47c27's message names the first of these as its mutation check. The ticket did order the equivalence property deleted because its reference was gone, but nothing was put in its place, and the gap it guarded leads to a wrong commit rather than a decline. The product code is correct today, so this is only a test gap. Running the two mutations against the borzoi-sema and borzoi suites would settle it.

## 4. The memo test never runs a constructor that records gaps, which is the case its name claims

R3: a test checks less than it claims. In `106494109`, at `crates/sema/src/assembly_env.rs:12569`.

**What goes wrong.** This commit removes the memo reset from the product path. Soundness now rests on `from_projections` and `from_views` filling no memo before they call `record_gaps`. Suppose `record_assembly_auto_opens` (called just before `record_gaps`) asked a memoised question such as `open_namespace_fold_surfaces` or `core_attribute_aliases`. The gaps would then be recorded under a filled memo, and the env would answer as if nothing were missing. `an_env_is_told_its_gaps_while_it_holds_no_memo` would still pass. The code is correct today: I read `index_roots`, `record_assembly_auto_opens` and their helpers, and none touches a memo.

**Evidence.** The test's 'newly built env' is `AssemblyEnv::from_entities(vec![module_entity(..)])`. `from_entities` (line 1671) calls only `existence.add` and `index_roots`, never `record_assembly_auto_opens` or `record_gaps`. Every other env in the test comes from `lacking`, a test-support function that drops the memos itself through `without_memos`. `record_gaps` says 'the env must hold none' but does not assert it.

**Suggested fix.** Build the 'newly built env' in that test through `from_projections`, with an auto-open path and every gap, and assert `filled(..)` is empty. The same env can serve the previous finding's assertions.

**Second reader.** The test (12569) builds its 'newly built env' with AssemblyEnv::from_entities. That calls only existence.add and index_roots (1671-1682), never record_assembly_auto_opens or record_gaps. Every other env in the test comes from `lacking`, which clears the memos through without_memos before calling record_gaps. So the test never runs a constructor that records gaps (from_projections or from_views), though its doc says 'a built env holds no memo ... so no gap is recorded under a memo'. record_gaps states the precondition but does not assert it. I found no other test that checks memos are empty after from_projections or from_views. A test with a dropped type as a constructor input (10481) could catch a prematurely filled memo only if that memo's answer is the one it asks about. The product is correct today: record_assembly_auto_opens and its helpers read the entity table and touch no memo. This is a minor coverage gap, not a live bug.

## 5. The commit message says "Suites: see below." and nothing follows

R4: tidiness. In `6bf4a1daa`, at `commit message of 6bf4a1daa, last line`.

**What goes wrong.** A reader who wants to know whether the `borzoi` suite or the assembly-cache tests ran on this commit finds only the pointer. The ticket's "Done when" requires the assembly cache tests to pass and lists `borzoi` as the suite to run. The brief says to give each group's result, or to say plainly that something wasn't run. The message does neither.

**Evidence.** The message ends: "Ran: cargo fmt; clippy ...; both new tests and `a_projection_hands_its_gaps_to_the_constructor`. Suites:\nsee below." That is the last line. The ticket says: "the test and the assembly cache tests pass" and "**Suites.** borzoi".

**Suggested fix.** Replace "Suites: see below." with the `borzoi` suite's result, or with a statement that it wasn't run on this commit.

**Second reader.** Confirmed. The message of 6bf4a1daa ends "Suites:\nsee below." with nothing after it. The repository has no git notes, the commit is the tip of its ref, and no later commit supplies the result. The brief requires the body to give "which test groups you ran and their results. Say plainly if something wasn't run". The ticket lists the `borzoi` suite and requires the assembly cache tests to pass. The message names only the two new tests and `a_projection_hands_its_gaps_to_the_constructor` as run, so the suite's status is neither given nor disclaimed. This is hygiene in the commit message, so R4 is right.

## 6. The plan doc and a test still describe marking an env after a fold, which can no longer happen

R4: tidiness. In `106494109`, at `docs/resolve-what-a-request-reads-plan.md:487`.

**What goes wrong.** A reader of Stage 6a is told 'The memo resets with the env's fold memos, which every `mark_*` mutator resets; the seed reads a mark through `implicit_union_cases`', and that a named test fails 'Without the memo's reset'. No `mark_*` mutator and no reset exist. The named test, `a_dropped_type_marked_after_a_fold_still_withholds_every_implicit_case`, now only checks that the test helper `lacking` drops memos. The product cannot reach the state it names.

**Evidence.** docs/resolve-what-a-request-reads-plan.md:486-495 has the quoted text. crates/sema/tests/all/assembly_union_case_table.rs:2263-2290 says 'a dropped type marked after a fold has read the seed must still withhold' and 'commits before the mark', then calls `lacking(&env, &[Gap::DroppedType(Vec::new())])`. The commit message says it deleted the mark-after-a-first-query halves of the tests and updated the docs naming the marks. Its check, `rg 'mark_(referenced|extension|namespace)'`, cannot match the literal `mark_*`.

**Suggested fix.** Delete the test: `a_dropped_type_in_an_empty_implicit_namespace_withholds_every_implicit_case` just above it covers the product behaviour. Cut the doc's sentences about the reset and that test.

**Second reader.** docs/resolve-what-a-request-reads-plan.md:486-495 still says the memo 'resets with the env's fold memos, which every `mark_*` mutator resets', and that the named test 'marks a dropped type after a fold has read the seed'. 106494109 deleted all four marks, drop_memos and reset_fold_memos, and touched neither this doc nor assembly_union_case_table.rs. The commit's check, rg 'mark_(referenced|extension|namespace)', cannot match the literal `mark_*`. It fixed the same wording in docs/sema-interning-plan.md, so this one was missed. The test at assembly_union_case_table.rs:2263-2290 still speaks of a type 'marked after a fold', but it now calls `lacking` on a filled env. That only checks that the test-support clone drops its memos, a state the product cannot reach. The test just above it covers the product behaviour. Nothing answers wrongly, so this is stale text and a redundant test.

## 7. from_projections' doc names `record_projection_gaps`, which this commit renamed away

R4: tidiness. In `106494109`, at `crates/sema/src/assembly_env.rs:1781`.

**What goes wrong.** The doc says the gaps 'are applied after the assemblies are indexed, in the order `record_projection_gaps` gives.' No such function exists at the head. It is a plain code span and not an intra-doc link, so rustdoc's `-D warnings` does not catch it.

**Evidence.** A search of the tree for `record_projection_gaps` finds only this line. The function is `record_gaps` (line 1904).

**Suggested fix.** Say `record_gaps`, or delete the sentence.

**Second reader.** Confirmed. assembly_env.rs:1780-1781 says the gaps are applied 'in the order `record_projection_gaps` gives'. A search of crates and docs finds that name only on this line. 872c47c27 introduced the function as record_projection_gaps, and 106494109 renamed it to record_gaps (1904). The commit updated the ProjectionGaps doc link but missed this plain code span, which rustdoc does not check. The effect is a wrong name in a doc comment and nothing more.

## 8. record_gaps' doc makes two claims the code does not keep

R4: tidiness. In `106494109`, at `crates/sema/src/assembly_env.rs:1893`.

**What goes wrong.** (1) The doc calls `record_gaps` 'the one way an env learns what it lacks'. The constructors also set the same facts directly. Examples are a rootless input with no manifest identity, a rootless input with auto-opens, an auto-open target its contributor does not visibly declare, and a view whose existence index cannot be read. (2) It says 'Every memo reads these facts, so the env must hold none'. Several memos read none of them. Someone auditing where incompleteness enters an env would stop at this function and miss the other sites.

**Evidence.** (1) `env.assembly_identities_incomplete = true` at 1860; `env.extension_surface_unknowable = true` with `env.existence.mark_unknowable()` at 1872-1873; the same pair in `record_assembly_auto_opens` at 2368-2369; `env.existence.mark_unknowable()` in `from_views` at 2189. (2) `augmentation_member_names` (3043) reads only `self.nodes`. `build_contested_surface_members` (3619) reads only the contested opens, the type index and provenance. `extension_custom_operations` applies the facts outside its memo (5389). cc9588e72's own message says some memos 'don't read what those marks set'.

**Suggested fix.** Narrow both sentences: 'records what the host says it failed to read', and 'a memo may read these facts, so the env must hold none'.

**Second reader.** Both sentences are false as written. (1) The doc calls record_gaps 'the one way an env learns what it lacks'. The constructors also set the same facts directly: assembly_identities_incomplete at 1860, extension_surface_unknowable with existence.mark_unknowable() at 1872-1873 and again in record_assembly_auto_opens at 2368-2369, and existence.mark_unknowable() in from_views at 2189 when the index cannot be read. The opening words 'what the host failed to read' narrow it a little, but the 2189 case is itself a failed read. (2) The doc says 'Every memo reads these facts'. augmentation_member_names (3043) reads only self.nodes. build_contested_surface_members (3619) reads only the contested opens, the type index and provenance. extension_custom_operations applies the flags after its memo (5389). cc9588e72's message also says some memos do not read what the marks set. The precondition itself, that the env must hold no memo, is sound and conservative, so only the wording is wrong.

