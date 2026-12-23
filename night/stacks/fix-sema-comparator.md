# Fix what the review found in `sema-comparator`

Stack `fix-sema-comparator`. Branch: `claude/night/fix-sema-comparator`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-comparator.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-comparator` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-comparator
    git switch -c claude/night/fix-sema-comparator FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-comparator`, so the coordinator knows you have finished.

## 1. The reverse check's prefix rule still accepts a class under DupModule against a record field under Dup, by rendered name

R3: a test checks less than it claims. In `b793378a0`, at `crates/corpus-diff/src/lib.rs:4853`.

**What goes wrong.** Use the commit's own `dup_module_env()`. Our answer is `Resolution::Entity(nested_in(&env, "DupModuleModule", "R"))`, the class `DupModule.R`. The record is the field `Dup.R.F`: `dup_record("Demo.DupModule.R.F", "field", Some(RecordValueKind::Field), &[("DupModule", 0), ("R", 0)], "F")`. `assembly_resolution_confirms_decl` returns true. `exact` is false because `kind_admits` wants kind `type`, but `below` strips our name `Demo.DupModule.R` from the raw rendered name, leaves `.F`, and accepts. The record lies below `Dup.R`, not `DupModule.R`, so it should be refused. The same happens for the class `DupModule.E` against a field of the exception `Dup.E`. The commit claims the comparator 'never accepts, by rendered name, an answer that is a type or a type's member' in this layout, and that corpus-diff's reverse check asks the guard too. Only the exact half of the reverse check does.

**Evidence.** lib.rs:4847-4848 `let exact = kind_admits(..) && assembly_full_name_agrees_for(..)` reaches the guard. lib.rs:4853 `let mut candidates = vec![expected.full_name.clone()];` then feeds `expected_full.strip_prefix(&actual.full_name).is_some_and(|tail| tail.starts_with('.'))` for every `Resolution::Entity`, and the function returns `exact || below`. `rendering_is_shared` is called only at test_support.rs:662. The new test tries `assembly_resolution_confirms_decl` only with exact-name records, never with one below the answer.

**Suggested fix.** In `assembly_resolution_confirms_decl`, offer `expected.full_name` as a prefix candidate only when `!rendering_is_shared(env, res)`. This costs nothing for `DupModule.R`'s own members: their path `[(DupModuleModule,0),(R,0)]` still certifies `Demo.DupModule.R.F` through `certified_expected`. Pin the pair above. Otherwise, narrow the claim to the exact-name route.

**Second reader.** Traced, and I found no guard that stops it. assembly_names_agree passes (both sides are Demo). `exact` is false because kind_admits wants `type` and the record is `field`. `candidates` starts with the raw expected.full_name `Demo.DupModule.R.F`; stripping our `Demo.DupModule.R` leaves `.F`, so `below` is true and the function returns true. The structural route would refuse: compiled `DupModule` does not match `DupModuleModule` in chain_position. It is only an extra candidate, so it cannot veto. FCS does render the field this way: a record's FSharpField is Item.RecdField, then fullDisplayTextOfRecdFieldRef, which uses the parent's EnclosingMangledPath. The record lies below Dup.R, not below our answer, so this is a false accept by rendered name for an answer that is a type. The commit claims the comparator 'never' does that and says corpus-diff's reverse check asks the guard too; the ticket says assembly_resolution_confirms_decl 'must ask it too'. Commit 65dca7a74 lists the prefix rule as left out of its own claim, but b793378a0 does not. The prefix rule's leniency about sort does not excuse it, because the record is not below the answer at all. The new test only tries records with the answer's exact name.

## 2. A union case, a nested module and a nested module's value under DupModule still agree with the same-named one under Dup, and neither the message nor the doc says so

R3: a test checks less than it claims. In `b793378a0`, at `crates/sema/src/test_support.rs:691`.

**What goes wrong.** Put a union `U` with case `UC` in both suffixed modules. Our answer is `Resolution::UnionCase { union: DupModule.U, case: UC }`. The record is FCS's for `Dup.U.UC`: kind `unioncase`, full_name `Demo.DupModule.U.UC`, path `[(DupModule,0),(U,0)]`, leaf `UC`. `assembly_answer_agrees` returns true and should return false. The kinds match, the leaves match, both sides sit under three identifiers, we also render `Demo.DupModule.U.UC`, and `rendering_is_shared` returns false for any `UnionCase`. The same holds for a nested module `Inner` in both (kind `module`), and for its value `x` in both (kind `member`, value kind `Module`). The message says 'Two pairs of one sort were still accepted', and its 'Left out' section names only the LSP test. Issue #1422's done-when is that the comparator refuses any answer spelled logically whose enclosing module's logical name is a sibling's compiled name. On this branch every answer is spelled logically.

**Evidence.** test_support.rs:685-697 returns false for `UnionCase { .. }`, for `Entity` when it is a module, and for `Member` when its parent is a module. The doc opens 'Whether FCS may render another declaration with our answer's rendered name', and FCS does so for these answers. `assembly_resolution_decl` spells a union case with `env.entity_full_name(union)`, which is the logical name. FCS's `fullDisplayTextOfUnionCaseRef` goes through `fullNameOfEntityRef`, whose parent path is `nlr.EnclosingMangledPath` (TypedTreeOps.FreeVars.fs), so `Dup.U.UC` renders as `DupModule.U.UC`.

**Suggested fix.** Add `Resolution::UnionCase { union, .. } => union` to the `declarer` match. It costs nothing, because the structural route already certifies a case's own record through its union. For the module and module-value pairs, say in the doc comment and the commit message that they still agree and are left to #1002.

**Second reader.** The behaviour is as reported. For UnionCase{DupModule.U, UC} against the record of Dup.U.UC, the kind is `unioncase`, the leaf is `UC`, both sides have three enclosing identifiers, both render `Demo.DupModule.U.UC`, and rendering_is_shared returns false for every UnionCase. So assembly_answer_agrees returns true. FCS's rendering checks out: fullDisplayTextOfUnionCaseRef goes through fullDisplayTextOfTyconRef and EnclosingMangledPath. A nested module, and a nested module's value, pass the same way through the two is_module exclusions. The best defence is that the commit and the ticket limit the claim to 'a type or a type's member', so the claim sentence itself is not false. That is not enough. Issue #1422's done-when is refusing any logically spelled answer whose place a sibling's compiled name also spells. The message says 'Two pairs of one sort were still accepted', which reads as the full list and is not. Its 'Left out' section does not name these pairs, though the brief requires saying what the claim leaves out. The doc comment opens with the general question and does not say that a false answer here still allows a shared rendering. The false accept existed before this commit. Closing the union-case half is cheap, since a case's own record certifies structurally through its union. The module and module-value half belongs with #1002 and only needs to be stated.

## 3. The claim covers nested sibling modules, but no test exercises that arm

R3: a test checks less than it claims. In `b793378a0`, at `crates/sema/src/test_support.rs:706`.

**What goes wrong.** Replace `Some(parent) => env.children(chain[parent]).to_vec()` with `Some(_) => Vec::new()`. The comparator then accepts a class `Outer.DupModule.E` against the exception `Outer.Dup.E`, rendered `Demo.Outer.DupModule.E`. Every test in the commit still passes. The message states the domain as 'a suffixed `Dup` beside a suffixed `DupModule`, at top level or nested'.

**Evidence.** `dup_module_env` ends `AssemblyEnv::from_entities(vec![dup, dup_module])`, with both modules at top level. The only other environment used is `plain_env`, with one top-level module. In both, the only module in the chain is at position 0, so only the `None` arm of `position.checked_sub(1)` runs. No other test in the repo names `rendering_is_shared` or builds two suffixed sibling modules.

**Suggested fix.** Run the two one-sort pairs a second time with `dup` and `dup_module` as the `nested_types` of a plain module `Outer`. Otherwise, drop 'or nested' from the claim.

**Second reader.** The production arm looks correct by reading, but nothing tests it. In dup_module_env and plain_env every module is top level, so the only module in any chain is at position 0. Position 1 is a class, which returns early at `!env.is_module(module)`. So `Some(parent) => env.children(chain[parent])` is never evaluated in the #1422 tests. A search of the crates finds no other test that names rendering_is_shared or builds a suffixed module beside a sibling compiled to its logical name. Other tests with nested modules have no such sibling, so replacing the arm with an empty Vec would give them the same answer. The mutant would accept class Outer.DupModule.E against exception Outer.Dup.E. The commit states the domain as 'at top level or nested', and the brief asks for a mutation check on any new guard. Running that mutant would confirm it survives, but the reading is clear.

## 4. The "reported no kind" assertion in the union-case test now grades a `member` record, not an unkinded one

R3: a test checks less than it claims. In `95df7d3eb`, at `crates/corpus-diff/src/lib.rs:6485`.

**What goes wrong.** `a_union_case_agrees_only_with_a_union_case_record` ends with "An oracle that reported no kind cannot vouch for a case either" and builds `unkinded` from `oracle_decl(..)`. This commit changed `oracle_decl` from `kind: None` to `kind: Some("member")`, so `unkinded` is a `member` record. The assertion repeats the `"member"` row of the loop just above it. If `kind_admits` started accepting a union case against `kind: None`, this assertion would still pass. The None case is still covered by the new table test `a_union_case_agrees_only_with_its_own_sort`, so no coverage is lost overall. This assertion just no longer checks what it says.

**Evidence.** lib.rs:6485-6487: `// An oracle that reported no kind cannot vouch for a case either.` / `let unkinded = oracle_decl("Demo.Holder<_>.Case", &[("Holder`1", 1)], "Case", false);` / `assert!(!kind_admits(&env, res, &unkinded));`. The helper at lib.rs:6130-6133 sets `kind: Some("member".to_string())`. At 6d7b573a1 the same helper had `kind: None`. The loop above already covers `for other in ["member", "type", "field"]`.

**Suggested fix.** Delete the `unkinded` lines, since the RECORD_SORTS table already grades `(None, false, None)` for a union case. Alternatively, build it as `AssemblyDecl { kind: None, ..oracle_decl(..) }`.

**Second reader.** Confirmed by reading. At 6d7b573a1 `oracle_decl` set `kind: None`. 95df7d3eb changed it to `Some("member")` but left `unkinded = oracle_decl(..)` under the comment "An oracle that reported no kind cannot vouch for a case either". `unkinded` is now the same record as `record("member")`, which the loop just above already checks. The assertion would still pass if `kind_admits` accepted a union case against `kind: None`. The None case is covered elsewhere: `RECORD_SORTS` includes `(None, false, None)` and `a_union_case_agrees_only_with_its_own_sort` runs it. So this is a mislabelled, redundant assertion and not a coverage hole. Minor.

## 5. The doc comment says only a module's two names differ, which is false for a type with [<CompiledName>]

R4: tidiness. In `b793378a0`, at `crates/sema/src/test_support.rs:673`.

**What goes wrong.** Take `[<CompiledName "DupModule">] type X` beside a suffixed module `DupModule` (compiled `DupModuleModule`). The projection gives the type `metadata_name = "DupModule"` and `source_name = "X"`, so the predicate matches a sibling that is not a module. Types under `DupModule` then lose the rendered route, although nothing renders through `X`'s compiled name. The effect is only an extra refusal, but the comment gives this as the reason the code doesn't check the sibling's kind.

**Evidence.** The comment reads 'Only a module's two names differ, so the sibling is a module.' `entity_source_name` in crates/assembly/src/fsharp_pickle_merge.rs:571-580 returns a source name for a `[<CompiledName("Foo")>] type Bar`. `FSHARP_CORE_RENAMED` in crates/sema/src/ty.rs lists nine such types (`FSharpList`/`List` and others). `chain_position`'s own doc in test_support.rs also discusses `[<CompiledName "C">] type A<'T>`.

**Suggested fix.** Delete that sentence, or add `env.is_module(sibling)` to the final predicate so that it becomes true.

**Second reader.** The sentence 'Only a module's two names differ, so the sibling is a module' is false. entity_source_name (fsharp_pickle_merge.rs) returns the logical name for any type whose pickled compiled_name differs, and the merge writes it to source_name while metadata_name keeps the TypeDef's name. So `[<CompiledName "DupModule">] type X` has metadata_name `DupModule` and leaf `X`, and it satisfies the final predicate, which does not check the sibling's kind. It can legally sit beside a suffixed module compiled `DupModuleModule`. chain_position's doc in the same file already discusses types with [<CompiledName>]. The only effect is an extra refusal by the comparator on a contrived shape, not a false accept, so this is a wrong comment and R4 is the right label. Deleting the sentence or adding env.is_module(sibling) fixes it.

## 6. Two commit messages still hold the placeholder `SUITES-PENDING` where the test results belong

R4: tidiness. In `65dca7a74`, at `commit messages of 65dca7a74 and 25ee5c70c`.

**What goes wrong.** Merging these commits as they are puts the literal line `SUITES-PENDING` into main's history. A reader also cannot tell whether borzoi-sema, borzoi-corpus-diff, borzoi or the resolve-corpus sweep passed with the leaf, count and value-kind checks in place. Those checks can turn currently matching corpus sites into divergences, and the whole-project gate is stated as not run. Only 95df7d3eb records results.

**Evidence.** `git log -1 --format=%B 65dca7a74` line 65 and `git log -1 --format=%B 25ee5c70c` line 58 both read `SUITES-PENDING`, followed by `Not run: the whole-project corpus gate`. night/brief.md, "The commit", requires "which test groups you ran and their results. Say plainly if something wasn't run."

**Suggested fix.** Run the listed suites, the resolve-corpus sweep and the whole-project gate, then replace the placeholder in both messages with the results.

**Second reader.** Confirmed with `git log`: 65dca7a74 (line 65) and 25ee5c70c (line 58) both contain the literal line `SUITES-PENDING`, followed only by "Not run: the whole-project corpus gate". The brief requires each commit body to say which test groups ran and their results, and to say plainly if something wasn't run. The placeholder does neither. The report undercounts: the head commit b793378a0 has the same placeholder at line 41, so three messages need fixing. This is a commit-message defect, not evidence that any suite fails.

## 7. The doc of `logical_full_name` says a constructor's name is returned unchanged, but the code turns it into `Demo..ctor`

R4: tidiness. In `65dca7a74`, at `crates/sema/src/test_support.rs:215`.

**What goes wrong.** `logical_full_name("Demo.Holder", "Holder", Some(".ctor"))` is an ordinary constructor record as all three builders make it. The full name does end in the display name, so `logical_head` returns `("Demo.", ".ctor")` and the result is `Demo..ctor`. The doc says a constructor's full name "does not end in its display name, so it is returned unchanged". That holds only when the use wrote an abbreviation. This commit rewrote the function's body into `logical_head`, and its message states the real behaviour ("giving `Demo..ctor`"), but it left the sentence in place. The new test's doc repeats the error: "a constructor, whose full name and leaf are its type's", although the record it builds has leaf `.ctor` and full name `Demo..ctor`. A reader would conclude that the rendered route accepts constructor records. For an unabbreviated use, only the structural route does.

**Evidence.** test_support.rs:215-217: "a constructor's full name is its type's, which does not end in its display name, so it is returned unchanged." `logical_head` (line 238) does `full_name.strip_suffix(display)?` and then `head.ends_with('.').then_some((head, logical))`. The commit message says: "its logical name is `.ctor`, which `logical_leaf` (like `logical_full_name`, giving `Demo..ctor`) swaps in". corpus-diff lib.rs:7365-7366 has the test doc, and the `ctor` closure below it passes `Some(".ctor")`.

**Suggested fix.** Correct both comments: a constructor's name becomes `<enclosing>..ctor` unless the use wrote an abbreviation, so the structural route is the one that accepts it.

**Second reader.** Confirmed. `logical_full_name("Demo.Holder", "Holder", Some(".ctor"))` goes through `logical_head`: the logical name differs from the display name, `strip_suffix("Holder")` gives "Demo.", and that ends in '.', so the result is `Demo..ctor`. The doc says a constructor's full name "does not end in its display name, so it is returned unchanged", which is false for an ordinary constructor use. fcs-dump does emit `LogicalName` for constructors, and all three builders pass it. The sentence and the behaviour predate 65dca7a74, but that commit rewrote the body, states the real behaviour in its message, and left the sentence. It also added a new wrong comment on `quoted_operator_and_constructor_records_still_agree` ("a constructor, whose full name and leaf are its type's"), while that test's `ctor` closure builds `Demo..ctor` with leaf `.ctor` for the unabbreviated rows. Only comments are wrong: the structural route still accepts these records.

