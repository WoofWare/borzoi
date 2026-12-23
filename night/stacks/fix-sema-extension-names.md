# Fix what the review found in `sema-extension-names`

Stack `fix-sema-extension-names`. Branch: `claude/night/fix-sema-extension-names`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-extension-names.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-extension-names` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-extension-names
    git switch -c claude/night/fix-sema-extension-names FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-extension-names`, so the coordinator knows you have finished.

## 1. The receiver of an active-pattern get/set property is still not bound, so its body resolves the receiver's name to an outer binding

R2: wrong on contrived input. In `611d81c04`, at `crates/sema/src/resolve/types.rs:1576`.

**What goes wrong.** Input, which parses cleanly:

module M
let x = 1
type T() =
    member x.(|P|_|) with get () = x

The head reads as segments ["x"] with active_pattern = true. resolve_get_set_member asks for two or more segments, so it passes None to instance_receiver_entries, which pushes only `base` and `_`. The body's `x` then looks up the module-level `let x`, which no `open` or barrier has staled, and commits to it. FCS binds `x` to the property's receiver (`this`, of type T). The right answer is the receiver or a decline.

The parent commit gave the same wrong answer. This commit rewrites the site, keeps the behaviour on purpose (message: "both as before") and adds a comment stating it as the rule. The sibling site, resolve_member_binding, handles the same head correctly through parts.receiver().

**Evidence.** types.rs:1576-1583: "an active pattern's name beside one segment leaves the property no receiver here", then `(parts.segments.len() >= 2).then(|| parts.segments.first())`.

extension_names.rs:718 `MemberHeadParts::receiver` already uses `needed = if self.active_pattern { 1 } else { 2 }`, and its doc gives `x` of `x.(|A|_|)` as the receiver. The commit's own grid row pins `member x.(|Big|_|) with get () = None` to viewed(["x"], true).

FCS: ParseHelpers.fs mkSynMemberDefnGetSet keeps the outer long identifier (`lidOuter`, here [x; |P|_|]). CheckExpressions.fs:2578 matches `[thisId;memberId] -> NormalizeInstanceMemberBinding`, and AnalyzeRecursiveInstanceMemberDecl pushes thisId onto the right-hand side as the `this` lambda. cst's diff_ast_member_dotted_active_pattern_get_set shows that the shape parses in both. infer_extension_scope_grid's an_active_pattern_property_declines_its_own_name shows that FCS type-checks and binds such a property.

**Suggested fix.** In resolve_get_set_member, pass `parts.receiver()` to instance_receiver_entries, as resolve_member_binding does. Delete the `segments.len() >= 2` test and the two-line comment. Add `member x.(|P|_|) with get ()` to member_head_tests as a head whose body use is a Local.

**Second reader.** I traced this by reading and found no guard. For `member x.(|P|_|) with get () = x`, cst builds a GetSetMember whose head_pat has LONG_IDENT [x] and a sibling ACTIVE_PAT_NAME. The commit's own grid row pins that head as segments [x], active_pattern = true. At types.rs:1573-1590, `segments.len() >= 2` is false, so instance_receiver_entries(None, ..) pushes only `base` and `_`. This is the Viewed arm, so hide_bindings_from_unviewed_receiver does not run and nothing stales the outer `let x`. The body's `x` therefore commits to the outer binding. The commit reports the same commit-to-outer result for the Unviewed arm once its opacity bump is removed.

FCS disagrees. mkSynMemberDefnGetSet puts lidOuter ([x; |P|_|]) into the accessor's head pattern. NormalizeBindingPattern then matches `[thisId; memberId]` and binds x as the receiver. The existing test an_active_pattern_property_declines_its_own_name shows that FCS accepts and binds such a property.

This is a wrong answer, not a decline, and the ruling is that a wrong answer is a bug even on contrived input. It predates the commit, which says 'both as before'. But the commit rewrites the line, and its new comment states the wrong rule ('leaves the property no receiver here'), although parts.receiver() already gives the right token. The input is contrived, so R2 is right. A `body_use_of_x("member x.(|P|_|) with get ()")` test would confirm it by running.

## 2. sampled_next_file says it grades every seed unperturbed, but three of the 32 seeds' clean cases are never in it

R3: a test checks less than it claims. In `170f058b1`, at `crates/sema/tests/all/infer_extension_damage_sweep.rs:221`.

**What goes wrong.** all_cases goes through the seeds in name order and drops any text already seen. Three `damaged_` seeds are exactly a perturbation of a seed that sorts earlier. damaged_active_pattern_member is active_pattern_member with `=` inserted before `member` (label `Insert("=")@104`). damaged_and_group_call_before_declaration is and_group_call_before_declaration with `=` deleted (`Delete@112`). damaged_csharp_call_in_earlier_member is csharp_call_in_earlier_member with `member` deleted (`Delete@183`). Each text is kept only under the earlier seed's perturbation label, so its own `/clean` push is dropped. The sample keeps labels ending in `/clean` or whose FNV hash is 0 modulo the stride. With 82403 cases the stride is 274, and these three labels give 34, 86 and 13, so none is drawn. The ordinary suite therefore never grades these three known counterexamples before a reader, and check_pairs' per-clean-seed check never sees them. sampled_perturbations already had the same hole; the new test inherits it and repeats the claim.

**Evidence.** Line 221: `if seen.insert(source.clone()) { cases.push(Case { label, source }); }`, with each seed's perturbations pushed before the next seed's clean text. Filter in sampled_next_file: `c.label.ends_with("/clean") || fnv(&c.label).is_multiple_of(stride)`. Its doc (line 859): "The next file's gate after every seed unperturbed and a fixed sample of its perturbations". Commit message: "every clean seed and the fixed FNV sample of perturbations". I compared the seed files' texts and computed the three label hashes with a small script.

**Suggested fix.** In all_cases, push every seed's clean text in a first loop, then the perturbations, so a duplicate drops the perturbation's label and not the clean one. This also closes the hole in sampled_perturbations.

**Second reader.** I recomputed it from the seed files. damaged_active_pattern_member equals active_pattern_member/Insert("=")@104. damaged_and_group_call_before_declaration equals and_group_call_before_declaration/Delete@112. damaged_csharp_call_in_earlier_member equals csharp_call_in_earlier_member/Delete@183. Each source seed sorts first, so all_cases' `seen` set drops the damaged seed's own /clean case. With 82403 cases and SAMPLE 300 the stride is 274, and the three labels' FNV hashes leave 34, 86 and 13, so none is sampled. The seeds, JUNK list and case list are unchanged by this commit. sampled_next_file's doc ("every seed unperturbed") and the message ("every clean seed") are therefore false for three seeds. The full sweep does grade those texts, under the other labels. The hole already existed in sampled_perturbations, and this commit copies it.

## 3. The check that the incremental fold reused a reader is met by the clean pairs, where nothing was edited

R3: a test checks less than it claims. In `170f058b1`, at `crates/sema/tests/all/infer_extension_damage_sweep.rs:856`.

**What goes wrong.** Suppose the incremental fold stopped reusing the reader after any real edit to the first file. `incremental == cold` would then hold trivially, because everything is recomputed, and `assert!(reused > 0)` would still pass. For each `<seed>/clean` pair, case.first is the same text as case.clean. The first file is parsed again and recomputed, its contribution is unchanged, and the reader (the same tree instance) is reused. Those pairs alone keep `reused` above zero, so the check says nothing about the claim's "reached by editing the clean first file".

**Evidence.** Line 839 counts over all pairs: `let reused = graded.iter().filter(|g| g.reused_reader).count();`. The neighbouring count at line 834 excludes the clean pairs: `!p.label.ends_with("/clean") && g.recovered && g.calls > 0`. resolve.rs's doc on the fold: "a recomputed file that leaves the threaded state unchanged ... keeps the tail reusable too". grade_pair sets `edited[1] = clean_files[1].clone()`.

**Suggested fix.** Count `reused` only over pairs whose label does not end in `/clean`, as recovered_with_calls does.

**Second reader.** For a /clean pair, compile_list parses A.fs again, so same_tree fails and it is rebuilt. Its contribution equals the earlier one, so fold() keeps in_sync true. edited[1] is the clean tree itself, so reused[1] is true. `reused` counts all pairs, so `assert!(reused > 0)` passes on the no-edit pairs alone and doesn't show that any edited pair exercised reuse. The neighbouring recovered_with_calls count does exclude /clean. This is minor: the recorded 117 reused readers exceed the 32 seeds, so edited pairs are reused today, and resolve_incremental_diff tallies suffix reuse separately. The weakness is in the check, not in the current result.

## 4. The reader for damaged_open_bcl_namespace is itself damaged, so its call is declined whatever the first file holds

R3: a test checks less than it claims. In `170f058b1`, at `crates/sema/tests/all/infer_extension_damage_sweep.rs:580`.

**What goes wrong.** The seed damaged_open_bcl_namespace.fs has the line `open System. .Linq`. reader() copies any `open` whose first segment the seed does not declare, so the generated B.fs is `module Reader` / `open System. .Linq` / `open M` / `let r0 = (System.Collections.Generic.List<int>()).Select(fun x -> x)`. Our parser recovers from that `open`, so B.fs has damage of its own with `opens` set. The gate then declines `Select` through the unenumerated open, for the clean pair and for every perturbation of this seed. These pairs would pass with the first file's names missing from the fold, and they count towards the graded calls and `recovered_with_calls`. The commit claims "a two-file project whose second file is a clean reader", which is false for this seed.

**Evidence.** reader(): `let Some(path) = line.strip_prefix("open ")` ... `out.push_str(&format!("{line}\n"))` when the first segment is not in `own`; here `own` is {M} and the segment is `System`. extension_names.rs test a_damaged_open_is_one_fcs_may_keep: `damage_of("module M\nopen System. .Linq\nlet a = 1\n").expect("damaged")` with `assert!(d.opens)`. model.rs `opens_unenumerated` is `... || self.damaged_open()`. extension_scope.rs declines when `self.unenumerated_open && assemblies.extension_named_anywhere(name, is_static)`.

**Suggested fix.** Leave this seed out of pair_cases, since its extension comes from an assembly and not from the first file, and assert that every generated reader parses without errors.

**Second reader.** The seed is `module M` / `open System. .Linq` / a Select call. declared_paths gives {M}, and the open's first segment is `System`, so reader() copies the malformed open into B.fs unchanged. The unit test a_damaged_open_is_one_fcs_may_keep pins that this very line gives damage with `opens` true. opens_unenumerated() is then true for the reader, and the gate declines Select as OpenNotEnumerated whatever preceding_extension_names holds. So the commit's "second file is a clean reader" is false for this seed, and its pairs can't detect a loss of the first file's names, yet they can count in `calls` and `recovered_with_calls`. The other seeds still test the fold, as the recorded mutation (384 violations) shows. Dropping the seed fixes the clean-reader claim, but open_bcl_namespace's extension also comes from an assembly, so its pairs don't test the fold either.

## 5. The commit's Run line still holds the placeholders "FULL; SUITE; SWEEP.", so no result is recorded for the full sweep its claim covers

R4: tidiness. In `170f058b1`, at `commit message of 170f058b1, last "Run:" paragraph; tools/ci/corpus-sweeps.sh:60`.

**What goes wrong.** The claim is for every seed "under each of the damage sweep's existing perturbations". The only result the message records is sampled_next_file's 312 pairs. full_sweep_next_file runs all_cases, the same case list as the one-file sweep, which 61b81fcc2 counted at 82403 cases. The message gives no count, violation total, exit status or running time for it, and none for the crate's ordinary suite. The new test matches the existing filter `infer_extension_damage_sweep::full_sweep`, so CI's infer-extension-damage step now also makes one two-file FCS project request per case. The step list still says ~4 min, the figure from when the step ran only the one-file sweep. Whether the step passes, and how much of the sema sweeps job's 90-minute limit it uses, is not stated anywhere I read.

**Evidence.** Message: "Run: cargo fmt; clippy -p borzoi-sema --all-targets --all-features;\nFULL; SUITE; SWEEP." The two commits below it give real numbers in the same place ("82403 cases, 0 violations"). corpus-sweeps.sh:60 `"sema infer-extension-damage"      # ~4 min`; :133 `infer-extension-damage) ignored --test all infer_extension_damage_sweep::full_sweep ;;`. ci.yml's test-sema-sweeps job has `timeout-minutes: 90`.

**Suggested fix.** Before merging, run `bash tools/ci/corpus-sweeps.sh infer-extension-damage` and the crate suite, replace the placeholders with their results, and correct the ~4 min figure. If the full sweep was not run, say so and narrow the claim to the sample.

**Second reader.** The message of 170f058b1 ends literally with "FULL; SUITE; SWEEP.". It gives no result for the full two-file sweep or the crate suite; only sampled_next_file's 312 pairs are recorded. brief.md requires each commit to say which test groups ran and their results, and to say plainly if something wasn't run. The parent 61b81fcc2 does record "82403 cases, 0 violations" for the one-file sweep. full_sweep_next_file runs all_cases, matches the step's `infer_extension_damage_sweep::full_sweep` filter, and makes one census-project request per case. The step list still says ~4 min, and the CI job's limit is 90 minutes. Running the step would settle its time and whether it passes. The missing record is a fact either way.

## 6. FileCensus.references still says only uses-census-batch reports it

R4: tidiness. In `170f058b1`, at `crates/sema/tests/all/common/mod.rs:1289`.

**What goes wrong.** The commit adds census-project, whose rows carry `References`, and has invoke_fcs_dump_census_project_resident return them in FileCensus. oracle_env then depends on that field for the project census. The field's comment still says it comes from `uses-census-batch` only, so a reader would conclude it is None for a project census and that oracle_env must panic there.

**Evidence.** mod.rs:1289 at the head of the branch: "Every assembly the file was checked against (`uses-census-batch` only; empty where no check ran)." Program.fs censusProjectFiles returns `References = references`. The new helper's own doc says "with the `References` that [`invoke_fcs_dump_census`] reports too".

**Suggested fix.** Change the parenthesis to name both `uses-census-batch` and `census-project`.

**Second reader.** The comment on FileCensus.references still reads "(`uses-census-batch` only; empty where no check ran)". The commit's censusProjectFiles returns `References = references` in each checked row, invoke_fcs_dump_census_project_resident deserialises those rows into FileCensus, and grade_pair's oracle_env call panics if the field is None. The commit made the "only" false and did not update it. It is a stale comment with no effect on behaviour.

## 7. Two comments describe the reference pass as what the code used to be

R4: tidiness. In `59a03a2e1`, at `crates/sema/src/resolve/extension_names.rs:1120; crates/oracle-harness/src/hostile/boundaries.tsv:351`.

**What goes wrong.** AGENTS.md ("Comments") asks for the code's present state and not a delta from an earlier version. The doc on reference_damage opens "The single pass [`super::damage`] was, kept as the reference its two passes are held to", and the boundaries.tsv row says "the damage held to the single pass it replaces". Both only make sense to someone who knows the previous version. "Two passes" also doesn't match damage(), which makes up to four scans and then the name-building pass.

**Evidence.** extension_names.rs:1120, quoted above. damage() scans with `position(... stops_reading ...)`, `read.contains(&"open")`, `read.iter().any(... MEMBER_KEYWORDS ...)` and `spells_active_pattern(read)`, then calls `spelled_names(read)`. boundaries.tsv:351 reads "the damage held to the single pass it replaces".

**Suggested fix.** Describe it as it is: "A naive reference for [`super::damage`]: one pass that spells every token into the name sets while it looks for a member keyword, and discards them when there is none." In the tsv row, write "held to a naive single-pass reference".

**Second reader.** Both texts are there as quoted. The reference_damage doc says "The single pass [`super::damage`] was, kept as the reference its two passes are held to", and the boundaries.tsv row says "held to the single pass it replaces". AGENTS.md ("Comments") forbids wording framed as a delta from a previous version. The ticket asked for the old pass to be kept as a test reference, but that doesn't exempt the wording. "Two passes" is also loose: damage() makes separate scans for the stop, `open`, the keywords and the active-pattern clips, then builds the names. This is wording only.

## 8. Both commit messages hold unexpanded placeholders ("FULL; SUITE.", "SUITES.") where the test results belong

R4: tidiness. In `735ab9624`, at `commit message of 735ab9624, last line of the "Run:" paragraph; commit message of 611d81c04, same place`.

**What goes wrong.** A reader of main's history can't tell whether borzoi-sema's suite passed for either commit, or borzoi-corpus-diff's for 611d81c04. For 735ab9624 the message gives numbers for sampled_signatures only. It doesn't say whether the new ignored full_sweep_signatures, which CI's infer-extension-damage step will run, was ever run or passed. For 611d81c04 the ticket also asked for the resolve-corpus, infer-corpus-diff and infer-corpus-dump sweeps, and the message doesn't say whether they ran.

**Evidence.** `git show -s --format=%B 735ab9624` ends "Run: cargo fmt; clippy -p borzoi-sema --all-targets --all-features;\nFULL; SUITE." `git show -s --format=%B 611d81c04` ends "...with and without --all-features; SUITES."

The two lowest commits of the same stack give real results in that place, for example 61b81fcc2: "lib 363 passed, tests/all 1880 passed (40 ignored) ... 82403 cases, 0 violations". night/brief.md requires "which test groups you ran and their results ... Say plainly if something wasn't run." The parent, 170f058b1, has the same placeholders ("FULL; SUITE; SWEEP.").

**Suggested fix.** Replace the placeholders with the results of the runs, or with "not run: ..." for each suite or sweep that wasn't run.

**Second reader.** Confirmed with `git show -s --format=%B`. 735ab9624 ends its Run paragraph with 'FULL; SUITE.' and 611d81c04 ends its with 'SUITES.'. Neither message gives a suite result or says a suite was not run. 735ab9624 gives counts only for sampled_signatures and never says whether full_sweep_signatures was run. 611d81c04 says nothing about the borzoi-sema or borzoi-corpus-diff suites, or about the resolve-corpus, infer-corpus-diff and infer-corpus-dump sweeps the ticket asked for. night/brief.md requires 'which test groups you ran and their results' and 'Say plainly if something wasn't run'. The two lowest commits in the stack (59a03a2e1, 61b81fcc2) do give real results there. The parent 170f058b1 has the same placeholders.

## 9. The title says every reader of a member's head uses the views, but inference's reader still reads the raw head

R4: tidiness. In `611d81c04`, at `crates/sema/src/infer/project_types.rs:822`.

**What goes wrong.** For `type R = { X: int }` with `type R with member x.(|Hit|_|) v = None`, declared_member_names records the receiver `x` as the member's name. Its doc says it returns None when a member's name is not read off its head. A child kind added later under the head would pass this reader silently, which is what the title says can no longer happen. I found no wrong answer from it today: a wrong name here only makes a record field decline. The defect is the claim. The message's "What the claim leaves out" lists only other raw reads "in these walks" and does not mention this reader.

**Evidence.** project_types.rs:818-823, in declared_member_names: `MemberDefn::Member(mm) => { let Some(Pat::LongIdent(l)) = mm.binding().and_then(|b| b.pat()) else { return None; }; let tok = l.head().and_then(|h| h.idents().last())?; out.push(ident_text(&tok)); }`. There is no view and no active-pattern check. The commit's title is "sema: every reader of a member's head goes through the exhaustive views (#1206)". Its body lists only the walks in resolve/contributors.rs and resolve/types.rs.

**Suggested fix.** Narrow the title to the resolver's member walks, and name infer::project_types::declared_member_names under "What the claim leaves out".

**Second reader.** infer/project_types.rs::declared_member_names reads a member's head pattern with `l.head().and_then(|h| h.idents().last())`. It uses no view and has no active-pattern check, so the title's 'every reader of a member's head goes through the exhaustive views' is literally false. For `member x.(|Hit|_|) v` it records the receiver `x` as the member's name, although its doc says it answers None when a name is not read off its head.

The best defence is that the body's claim lists the exact sites covered, all in the resolver, so the claim itself is accurate. But the brief wants the title to say 'what is now true', and 'What the claim leaves out' names only other raw reads 'in these walks', so a reader is not told about this one. No wrong answer follows today: the names are used only to withhold record fields, and FCS's real name for such a member cannot match an ordinary field label. That makes it a wording defect, R4.

