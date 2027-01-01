# #2483: no references list for a type unless every identifier with its name is resolved

**Commit:** `7d9b8a391` on `claude/type-lists-need-every-spelling-2483`. It is one commit on `origin/main` (`780c3559c`).

- **History:** this is the restart the design review's verdict asked for (`VERDICT.md` on `claude/cloud-notes-2483-2483`). The parked branch is `claude/parked-explicit-constructor-references-2483` (`5a0ccfd25`), which went through three Codex rounds. This restart has had no Codex round. The commit message says it is a restart.
- **Earlier reports:** on this report branch, they are in its history.

## The rule

A project type's list is given only if every identifier whose key is the type's key has a definite record of the resolver at exactly that identifier: a definition, or a resolution that isn't deferred.
- **Where:** in the type's own file and every later implementation file. For a file analysed alone, that file only.
- **Otherwise:** the answer is the existing refusal, naming the document and the line.

**The key** is F#'s `LookupTypeNameNoArity`:
- remove the backticks, then a final `` `digits ``;
- for the declared name, also its short form without a trailing `Attribute`.

**Always refused:** a type declared in backticks, or whose name starts with `op_`. This is a new reason, `UsesUnknown::UnusualTypeName`, with its own message. I added it to the three lists that name every reason: the server's message test, `references_refusals` and the exhaustive census.

**Refusing too much is accepted.** The comment and the commit message say so, with the reason: #175 will send the uses found along with the refusal. They also name what is outside the claim:
- library types, which have no declaration here;
- signature files (#2208);
- exceptions, which are `ExceptionCase`, not `Type`.

**Kept as the verdict listed:** the single pass, `UnresolvedPlace`, the message, the refusal tests, and the changes to the exhaustive test with round 2's fixture ("a type listed across files").

**Deleted, about 590 lines net:**
- `spelling_of`, `in_a_path_to_a_value`, `after_a_value`, `names_a_value`, `non_trivia`, `unticked`, `Spelling` and `type_names`;
- the 56-row table and its test;
- the three "keeps its list" tests, now one test, `a_name_like_the_types_that_is_left_unresolved_refuses_the_list`, which pins the refusal and the line for each of the following written as the type's name:
  - a type parameter;
  - a statically resolved type parameter;
  - a member's name;
  - a module header.

## The two tests the verdict asked for

**1. The corpus gate's check of references also requires completeness** (`missing_type_use` in `corpus-diff`'s `handler_diff.rs`).
- **What it requires:** when the server lists a type declared in a project's implementation file, the list must hold every FCS record of the type, or of a call of one of its constructors, in an implementation file.
- **How a record is matched to the type:** by the same key `grade_references` uses (`symbol_id`), but ignoring the declaration range. An explicit `new` is declared at the `new`, not at the type.
- **When a record counts as listed:** when a location covers exactly its range, or is its last identifier.
- **What is skipped:**
  - a type F# declares in a `.fsi`, and uses in a `.fsi`, because they are outside the claim;
  - files FCS reported errors in.
- **Why the `.fsi` skip is there:** without it, the first regeneration diverged on WoofWare.Incremental's `[<Measure>] type stab`. It is declared in `StabilizationNum.fsi`, and FCS counts the implementation's declaration as a use of it.
- **It catches the bug:** with the handler's check removed, the gate reports 984 divergences. Before this change, the gate only confirmed that each listed place was a use.

**2. `references_type_spellings`**, a table of ten one-project rows graded by FCS:
- **The grading:** asked at the declaration, a row must refuse or list exactly FCS's uses, and which rows refuse is pinned.
- **Rows that list:**
  - plain;
  - used in backticks;
  - an attribute's short form in its own file.
- **Rows that refuse:**
  - plain with a `T 4` call;
  - ``T`1``;
  - ``T`0``;
  - an attribute's short form used from a later file;
  - an attribute's short form and its full form together;
  - `op_PlusPlusPlus` used as `(+++)`;
  - ``mod``.
- **Why most rows are one file:** with no referenced assemblies, the resolver resolves a later file's use of a type only where the assemblies show that no module path could take it. So a later file's uses are unresolved, and each row that should list keeps its uses in the declaring file.
- **A resolver gap:** in the declaring file, `[<MarkAttribute>]` written in full gets no definite record, though `[<Mark>]` does. So that row refuses, which is sound.

## Corpus

- **Against `origin/main`, with 0 divergences:** 335 places give no list where they gave one. That is 333 plain places and 2 perturbed ones, counted as each earlier figure was: 1,005 added lines, three probes per place.
- **Earlier figures:** round 1 of the parked branch refused 319 places, and round 2 refused 291.
- **Why this is still not far more:** round 2 won back 28 places through the path lookup, and this rule drops that lookup. The verdict expected at least 319, so it's under that by 16. I didn't put the module-header exception back.
- **One other line moved:**
  - **What:** WoofWare.Incremental `Incremental.fsi:95` `Observer`, in a signature file, was expected to be declined and used to be listed. It is now refused too, so its three lines drop out.
  - **Why:** it is in a signature file, which is outside the claim, and it now refuses under the new rule.
- **Nothing else moves.**

## Mutations

Each mutation was applied to the commit, the named tests were run, and the file was restored. The tests were `references_type_spellings`, `handlers_references` and `references_served_target_exhaustive`, plus the corpus gate for the last row.

| Mutation | Result |
|---|---|
| Don't strip a final `` `digits `` | caught by the spellings table |
| Don't refuse `op_` names | caught by the spellings table |
| Don't add the `Attribute` short form | survived at first; caught after I added the later-file attribute row |
| A deferred resolution counts as definite | caught by six tests |
| No identifier counts (check removed) | caught by six tests, and the corpus gate (984 divergences) |
| Don't refuse names declared in backticks | **survives** |

**Why the backtick refusal survives.** I couldn't write a backticked type that F# refers to in a way whose key the check misses. ``` ``mod`` ``` is written ``` ``mod`` ``` everywhere, and its key is `mod`. So the refusal only refuses more, and no FCS-graded test can tell it apart. It is in the verdict's rule, so I kept it.

## The independent review

One subagent got the commit and the issue, but not my reasoning, and was asked to break it. It found no hole in the server's rule. Its other points:

1. **The gate can't require constructor calls of generic types.** It said FCS names a generic type's records `Lib.Box`1` and its constructor calls `Lib.Box`. I checked this with `fcs-dump` on `type Box<'a>(x: 'a)` and `let b = Box 3`. Both the type's records and the call are named `Lib.Box`, and both have arity 1, so the keys match. No change.
2. **The gate is too strict for abbreviations.** With `type A = T` and `A 3`, it said `FullNameOfItem` names the call after `T`, while F# doesn't count it as a use of `T`. So the gate could demand a use the server rightly leaves out. The corpus doesn't hit this (0 divergences), and it would fail loudly, not hide anything, so I left it.
3. **The spelling table can't see an explicit `new`.** Its FCS side keeps uses declared at the type's own range, and an explicit `new` is declared at the `new`. The handler test `a_type_whose_constructor_is_called_gives_no_list` covers explicit `new` calls, and the gate's key ignores the declaration range. No change.
4. **Two theoretical gaps, neither producible as valid F#:**
   - ambiguous-label ranges, which the scan doesn't skip;
   - a `.fsx` file's implicit module used from later files. A later file's use would defer, so the list refuses.
5. **Uses in a `.fsi` of a type declared in a `.fs`** are FCS uses that the server never lists. That is outside the claim (#2208), and it was already the case before this change.

## Checks

| Check | On | Result |
|---|---|---|
| `cargo fmt --check` | `7d9b8a391` | pass |
| Workspace clippy, `-D warnings`, all targets, all features | `7d9b8a391` | pass |
| `borzoi` tests | `7d9b8a391` | 1,275 unit + 837 integration + 6 + 3 doctests pass |
| `borzoi-corpus-diff` tests, ignored included | `7d9b8a391` | 106 + 75 + 6 pass |
| The references groups, ignored included | `6f2d8fb55` (one rebase earlier) | 54 pass |
| Corpus gate, exact manifest | `6f2d8fb55` | 0 divergences; the manifest doesn't move |
| `cargo doc` for `borzoi` and `borzoi-corpus-diff`, `-D warnings`, private items | `c635996c6` | pass |
| Lint job (`hostile::`, manifest tests) | `c635996c6` | pass |
| Sweeps for `lsp` | `c635996c6` | 11 pass |

- **The rebases:** `origin/main` moved three times while the checks ran. After each rebase I reran at least clippy and the `borzoi` and `corpus-diff` tests, and after the first two the gate too.
- **Not rebased onto #2537:** after my last check, main gained #2537 (msbuild's `OtherFlags`). The branch isn't rebased onto it.
- **What changed between the rows' commits:** a clippy fix in a test (a type alias) and the rebases.

I didn't run codex.
