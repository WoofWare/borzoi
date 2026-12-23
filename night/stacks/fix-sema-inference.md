# Fix what the review found in `sema-inference`

Stack `fix-sema-inference`. Branch: `claude/night/fix-sema-inference`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-inference.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-inference` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-inference
    git switch -c claude/night/fix-sema-inference FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-inference`, so the coordinator knows you have finished.

## 1. In a declaration broken by `s.`, an annotated let pattern now types a lambda parameter from a tuple whose arity FCS reads differently

R2: wrong on contrived input. In `6d00e8697`, at `crates/sema/src/infer/expr.rs:723`.

**What goes wrong.** Input: `module M` / `let (g: string -> int, b) = ((fun s -> s.), 1,)`. The first recovery is the trailing dot, so the declaration is walked for its receivers. Our parser recovers `(…, 1,)` as a tuple of two elements, which matches the pattern's pair. `s` is therefore checked against `string`, and `receiver_type_at` at `s.` answers `System.String`, which completion serves. FCS keeps a third, error element. A 3-tuple against a 2-tuple type makes it check the elements against fresh types, so `s` is an unknown type at the dot and we should record nothing. Before this commit the right-hand side was walked with `Expected::Unknown`, which tainted `s`, and nothing was recorded. This is read from both sources, not run. An application of a tupled function (`two ((fun s -> s.), 1,)`) already had the same gap; this commit adds the let-pattern route.

**Evidence.** - expr.rs:723-726 now passes `Expected::Known(expected)`.
- The tuple arm (expr.rs:172 on) takes `arity = t.elements().count()` and never compares it with the commas.
- crates/cst/src/parser/expr.rs `continue_tuple_expr` breaks after a trailing comma, adding an error but no element.
- pars.fsy:5265-5269 (`tupleExpr COMMA ends_coming_soon_or_recover`) adds an `arbExpr` element.
- CheckExpressions.fs `CheckTupleIsCorrectLength` runs `tcArgs` on `NewInferenceTypes` when the lengths differ.
- members.rs:70-79 (`CallArgs::of`) already guards this recovery for method calls with `elements.len() != commas + 1`.
- The soundness argument on `Damaged` (finish.rs:50-56) says no receiver takes its type from context after the dot, and that a lambda's parameter is typed from context only as an application's or a pipe's argument. The let-pattern route breaks both statements.

**Suggested fix.** In the `Expr::Tuple` arm, decline with `Incomplete::Recovery` when the element count isn't the comma count plus one, as `CallArgs::of` does. That closes the application route too. Then correct the `Damaged` comment to name the annotated let pattern.

**Second reader.** Traced on both sides and found no guard.

Ours:
- `first_is_trailing_dot` looks only at the first recovery, so `Gen::walk` returns this LetDecl as Damaged and `damaged_receivers` walks it.
- The annotation lies before the dot, so `node_is_intact` lets it be read.
- `pattern_rhs` passes Expected::Known((string -> int) * 'b).
- `continue_tuple_expr` breaks after the trailing comma without adding an element, so arity is 2 and `tuple_element_expectations` splits the expected type by element.
- `function_split` gives the domain `string`, and `infer_long_ident_member` records the ground receiver at the dot. Tainting it has no effect because it is already ground.
- completion.rs reads `receiver_type_at`.

FCS:
- pars.fsy `tupleExpr COMMA ends_coming_soon_or_recover` adds an arbExpr, so there are 3 elements.
- `CheckTupleIsCorrectLength` then checks the arguments against NewInferenceTypes and raises an error, so `s` is an unknown type at the dot.
- Issue 706's table (`C.M((fun s -> s.), )` gives the two-argument overload) confirms that FCS counts the missing element.

Before the commit the walk used Expected::Unknown, which tainted the domain and recorded nothing. So this is a new wrong answer rather than a decline. It also contradicts the soundness argument on `Damaged`, which says a lambda parameter takes its type from context only as an application's or a pipe's argument. Running fcs-dump's completion sink on the input would settle it finally.

## 2. The new sibling-open floor makes the deep record-label sweep fail at its default 8 seeds

R3: a test checks less than it claims. In `27e65321fa1a3fbdb9c369ae7884832679e54ac9`, at `crates/sema/tests/all/record_label_gen_diff.rs:1753`.

**What goes wrong.** Run the ignored test `deep_record_labels_agree_with_fcs` with no environment variables. It runs seeds 0 to 7 at 100 blocks. At seed 5 (0xDEE90005) no must-commit probe has a sibling open in scope, so `assert_floors` panics with "only 0 must-commit probes behind an open of a sibling module (floor 1)". The resolver is right there, and seeds 6 and 7 are never graded. It should pass, because these floors are meant to catch a generator that has stopped exercising something. The commit ran only `BORZOI_RECORD_LABEL_SEEDS=5` (seeds 0 to 4), so it missed this. The sweep isn't in tools/ci or the workflows, so CI won't show it.

I didn't run the test. I ported the generator and the must-commit model to a short script. For the six seeds the author measured, it gives these minimums: 61 in the clean file, 54 in the opens file, 11 behind a Lib open, 115 in all, and 1 or 2 behind a sibling open. 60% of those is exactly the committed floors of 36, 32, 6 and 69. For seeds 5, 6 and 7 it gives 0, 0 and 0 sibling probes.

**Evidence.** The floor is `// One or two a sweep: a sibling's open must precede the winner.` then `("must-commit probes behind an open of a sibling module", t.must_commit_after_sibling_open, 1)`, scaled by `floor * blocks / 100` and checked by `assert!(n >= floor, ...)`. The deep test reads `BORZOI_RECORD_LABEL_SEEDS` with `.unwrap_or(8)` (line 1810) and calls `assert_floors(&t, blocks)` for every seed in `first..first + seeds`. The commit message says the floors come from "six sweeps (the default seed and five deep ones)" and that "The sibling count is one or two a sweep". The doc comment on `assert_floors` (lines 1729-1731) still says each floor is about 60% of the least of "nine sweeps ... (the default seed and eight deep ones)", which isn't true of the new ones.

**Suggested fix.** Take the sibling floor out of `assert_floors` and assert it only in `record_labels_agree_with_fcs`, whose fixed seed has 2 such probes. Correct the comment to say one sweep can have none, and correct the "nine sweeps" sentence for the floors measured over six.

**Second reader.** I could not refute it. I compared the reviewer's port (rl_port.py) with the Rust generator: RNG draw order, gen_items arms, frame floors, AutoOpen copies, the must_commit conditions and the extension-name filter. I found no discrepancy, and I re-ran the port. Its minimums over the default seed and deep seeds 0 to 4 are 61 clean, 54 opens, 11 behind a Lib open and 115 in total. 60% of those gives exactly the committed floors 36, 32, 6 and 69, which is strong evidence that the port is faithful. The sibling-open counts are 2,2,1,2,1,1 for those six seeds and 0,0,0 for deep seeds 5, 6 and 7.

In the code, `deep_record_labels_agree_with_fcs` defaults to 8 seeds from 0 and 100 blocks, and calls `assert_floors` after every seed. The sibling floor is 1*100/100 = 1, so seed 5 panics on `n >= floor` and seeds 6 and 7 are never graded. No guard exempts the deep run. The extension family sets only `extending_open`, so it adds nothing to the sibling count.

The commit message admits that only BORZOI_RECORD_LABEL_SEEDS=5 was run. The `assert_floors` doc comment still says 'nine sweeps ... eight deep ones', which is untrue of the new floors. The sweep is not in tools/ci or the workflows, so CI stays green and the failure appears only on a hand run. R3 is the closest label: the documented default sweep stops with a false failure and grades fewer seeds than it claims. I did not run the Rust test itself. Running it with BORZOI_RECORD_LABEL_FIRST_SEED=5 and BORZOI_RECORD_LABEL_SEEDS=1 would confirm it directly.

## 3. The commit deletes the only assertion of an unrelated test, which now checks nothing and breaks the clippy gate

R3: a test checks less than it claims. In `6d00e8697`, at `crates/sema/src/infer/tests.rs:925`.

**What goes wrong.** `partial_application_grounds_a_function_result` infers `let add a b = if a then (if b then 1 else 2) else 3` / `let g = add true` and ends there. If inference published no type for `g`, or a wrong one, the test would still pass. Its comment still says `g : bool -> int`. The binding `types` is now unused, so rustc's `unused_variables` warning fires in the test target. CI's `cargo clippy --all-targets --all-features -- -D warnings` turns that warning into an error.

**Evidence.** The commit's diff of infer/tests.rs, hunk `@@ -928,10 +928,6 @@`, removes `assert_eq!(types.get("g").map(String::as_str), Some("System.Boolean -> System.Int32"));` and nothing replaces it. At the head, lines 925-931 are only the comment and `let types = def_types(...);`. The parent commit ac0ffcecc still has the assertion. The program has no statement and no annotated pattern, so nothing in #704 changes its answer. The commit message doesn't mention the removal, and unlike #705's it has no `Ran:` line. .github/workflows/ci.yml:166 is the clippy step. I found no `allow(unused...)` in the crate's lib.rs, infer/mod.rs or infer/tests.rs.

**Suggested fix.** Restore the four-line `assert_eq!` on `g`.

**Second reader.** Confirmed. The commit's diff of crates/sema/src/infer/tests.rs removes the only assert_eq! on `g`. The parent ac0ffcecc has it. At head the test is just the comment and `let types = def_types(...)`, and nothing else in the file replaces it. `types` is now an unused local. I found no allow(unused) in lib.rs, infer/mod.rs or infer/tests.rs, and no lints table in either Cargo.toml. ci.yml's clippy step runs `--all-targets --all-features -- -D warnings`, so the unused_variables warning is an error. The commit message doesn't mention the removal.

## 4. The phase 3 plan still says completion offers no inherited members

R4: tidiness. In `5879889648512d18c7e62f14ec2bef0922abb506`, at `docs/sema-phase3-impl-plan.md:1396`.

**What goes wrong.** A reader who follows the pointer in the completion.rs module docs to `docs/sema-phase3-impl-plan.md` finds inherited completion listed as outstanding work. After this commit, completing on a `System.IO.DirectoryInfo` offers `FullName` from its base class, so the plan says the opposite of what the code does. The commit message says "The plan docs record the landing", but it updated only interface-walk-plan.md and type-checker-plan.md.

**Evidence.** docs/sema-phase3-impl-plan.md:1396-1397 at the head of the branch: "**Dot-completion of inherited members** — completion is still exact-entity only and does not offer members reached via the 3.x-inh base-class walk." Lines 1384-1385 of the same file: "**IW-3 (re-declaration hiding, qualified-path precision, inherited dot-completion) is the optional remainder.**" The commit's file list doesn't include this document. crates/lsp/src/handlers/completion.rs:27 refers readers to it.

**Suggested fix.** Delete the bullet at lines 1396-1397, and remove "inherited dot-completion" from the IW-3 list at lines 1384-1385.

**Second reader.** Confirmed by reading. At the head of the branch, docs/sema-phase3-impl-plan.md:1396-1397 still says 'completion is still exact-entity only and does not offer members reached via the 3.x-inh base-class walk', under the heading of remaining hard piles. Lines 1384-1385 still list 'inherited dot-completion' in the outstanding IW-3 remainder. Commit 5879889648 makes `public_instance_member_names` offer inherited members, and its LSP test asserts that `FullName`, declared on FileSystemInfo, is offered on a DirectoryInfo. So the plan now contradicts the code.

The commit says 'The plan docs record the landing', but it edited only interface-walk-plan.md and type-checker-plan.md. It removed the same claim from those two and missed this file. No later commit on the branch changes anything under docs since 27e65321fa. The document is live: it is not under docs/completed, type-checker-plan.md links to it, and the completion.rs module docs cite it, though for section 3.3b on parse shapes rather than for this bullet. The effect is documentation only, so R4 is right.

## 5. The module docs and two public `Incomplete` variants still describe the relations this commit started taking as dropped

R4: tidiness. In `6d00e8697`, at `crates/sema/src/infer/mod.rs:408`.

**What goes wrong.** A reader of the soundness argument in infer/mod.rs is told that a statement's `unit` relation is dropped and that an open statement ends the prefix. For `let f x = x; 1` the code now decides `x : unit` and publishes `unit -> int`. The doc on `CoercedPattern` says it marks a `let` pattern holding an annotation. No `let` pattern produces it any more.

**Evidence.** - mod.rs:408-410: "A statement is a check position whose unit relation is dropped… a statement type that is not ground after settling therefore marks the binding incomplete too." In contrast, expr.rs `infer_sequential` calls `self.decide(scope, v, unit)`.
- mod.rs:1011-1013: `CoercedPattern` is documented as "A `let` pattern holding an annotation, whose relation to the RHS is a coercion". Its only remaining use is patterns.rs:219, a typed pattern in a `match` clause.
- mod.rs:935: `OpenStatement` is "A statement whose type is not ground when it is walked", but it is now recorded only if the type is still open after the relation to `unit`.
- infer_local_let_diff.rs:663-665 still lists the statement's `unit` as "a relation we drop".
- The commit doesn't touch mod.rs.

**Suggested fix.** Rewrite the bullet at mod.rs:408 and the two variant docs to say what the code does now, and drop "or through the statement's `unit`" from the test comment.

**Second reader.** Confirmed. infer/mod.rs:408 still says "A statement is a check position whose unit relation is dropped", and that a statement type not ground after settling marks the binding incomplete. `infer_sequential` now calls `self.decide(scope, v, unit)`, so `let f x = x; 1` publishes `unit -> int`. The CoercedPattern doc says "A `let` pattern holding an annotation", but its only remaining producer is patterns.rs:219, a typed pattern at PatSite::Match. The OpenStatement doc says "not ground when it is walked", but it is now recorded only if the type is still open after the relation to `unit`. The comment on `a_local_left_open_by_a_dropped_relation_blocks_later_grounding` still lists the statement's `unit` as a relation we drop. The commit doesn't touch mod.rs, although the ticket lists that file and the brief requires comments to describe the code as it is now.

## 6. The plan doc and several tests still describe the parameter slot this commit deleted

R4: tidiness. In `ac0ffcecc`, at `docs/sema-phase3-impl-plan.md:761`.

**What goes wrong.** The plan says a parameter's type is published "never from the parameter's binder variable", because that variable is decoupled from the function type's slot. The code now does the opposite: `finish` reads the parameter's own variable, and no slot exists.

**Evidence.** - docs/sema-phase3-impl-plan.md:761-771 describes the slot and the decoupling as current. Line 965 says "binder and slot are tied". Lines 1151-1154 say the pattern probe "replays each slot-binder pair", which is the deleted `pattern_preempts_earlier_relation`.
- finish.rs now uses `binders.var(def)`.
- infer/tests.rs:616 is still named `slot_binder_reunification_lets_a_param_use_ground`, and its comment explains the deleted reunification. Lines 187, 196, 237, 275-276 and 338 also speak of a slot.
- infer_local_let_diff.rs:380 and 452 do too.
- The commit message says the module docs, finish.rs, binder_env.rs and bindings.rs were rewritten, and mentions neither the plan nor these tests.

**Suggested fix.** Delete or reword the three slot passages in the plan, rename the test, and replace "slot" with "variable" in the listed comments.

**Second reader.** Confirmed. docs/sema-phase3-impl-plan.md:761-771 says in the present tense that a parameter's type is published "never from the parameter's binder variable" and otherwise from its slot. finish.rs now reads `binders.var(def)`, and the commit deleted param_slots. Line 965 ("binder and slot are tied") and lines 1151-1154 (the pattern probe "replays each slot-binder pair") describe the deleted `slot_binder_reunify` and `pattern_preempts_earlier_relation`. These passages describe current behaviour, not the landed-stages history. In infer/tests.rs the test `slot_binder_reunification_lets_a_param_use_ground` and its comment explain the deleted reunification. Lines 187, 196, 237, 275-276 and 338 still speak of a slot, as do infer_local_let_diff.rs:380 and 452. ac0ffcecc touches neither the plan nor these comments. It is documentation only, with no effect on answers.

## 7. The commit message miscounts the manifest lines it says were all read

R4: tidiness. In `6d00e8697`, at `crates/sema/tests/manifests/infer_corpus_dump.txt:4101`.

**What goes wrong.** The message says 4 of the 9 moved files gain commits and 5 move only in the census. The manifest diff shows 3 that gain and 6 whose counts don't change.

**Evidence.** In the commit's manifest diff, effects.fs goes 68 to 72, sizes.fs 28 to 31, and tailcalls.fs 71 to 75 alone and 63 to 67 in its directory. The other six keep their counts: CheckComputationExpressions.fs 9, ComputationExprLibrary.fs 1, PipingWithDirectives.fs 2, CompilerAssert.fs 39, neg99.fs 2 and pos08.fs 69. The totals in the message (+11 and +11) match the three gaining files, and it names only those three.

**Suggested fix.** Change the message to say 3 files gain and 6 move only in the census.

**Second reader.** Confirmed from the manifest diff, which moves 9 lines. Three gain commits: effects.fs 68 to 72, sizes.fs 28 to 31, and tailcalls.fs 71 to 75 alone and 63 to 67 in its directory. Six keep their counts: CheckComputationExpressions.fs 9, ComputationExprLibrary.fs 1, PipingWithDirectives.fs 2, CompilerAssert.fs 39, neg99.fs 2 and pos08.fs 69. The message says 4 gain and 5 move only in the census, yet names only three gaining files. Its totals (+11 and +11) are right. This is an error in the commit message only.

