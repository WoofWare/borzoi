**Verdict: don't continue with this design. Keep the union reader's facts, and take private cases out of the name tables.**

I read everything and built nothing. I removed my scratch folder and the `refs/tmp-2104` refs.

**1. One cause: yes.** A declining entry isn't neutral. The walk reads entries to choose other answers: `head_case_classification` sends a dotted head to a module, `case_reference_scan` stops at the entry, and `Withheld` decides which arguments are walked. So "only takes answers away" is true of the entry's own name, not of the file. Two references with one path merely expose this.

**2. Recommended rule.** While walking, change nothing. If a bare name, a dotted head read as a value, or a pattern head gets an answer that was in scope before an `open` bringing in a private case of that name, remember its range. In `finish()`, turn those answers into `Deferred`.

- **Precedent:** `seal_assembly_readings` already sweeps this way.
- **Not inside `record`:** the walk reads some recorded answers back (`callee_kind`, `resolve_pat_types`, custom operations).
- **Hooks:** `record_name_use`, `resolve_provisional_case_head`, and the applied-head `record` in `resolve_pat_types`.
- **Names:** a list in `OpenScope`, filled by `open_assembly_module_fold` and `open_type_union_cases`. A later `open` supplying the name removes it. The file's own later declarations are compared by position. Forgetting a removal loses an answer; removing wrongly leaves `main`'s.

By construction, no recorded name can get a different answer. Inference runs afterwards on the swept result. I saw no fallback there that would answer more, but only the test below can show that.

**3. What goes and stays** (new-code sizes are estimates)

Goes:
- All sema source changes (120 added lines), including the `Withheld` rules and `unread_args`.
- `case_beside_pattern_grid` (477 lines, 6,748 manifest lines) and its fixtures. File it separately: it grades `main`'s own faults.
- The `Private`/`Hidden` variants. Instead leave `union_cases` alone and add `Entity::private_case_names`, so no existing reader changes. About 30 lines, plus test constructors.

Stays:
- `private_case_open_grid` and its fixture, with one change: under a refused head, only the head must be unanswered.
- The reader's comparison with FCS, adapted to the new field. It could land first.

New sema code: about 100 lines.

**What users lose:** the name alone, where something valid outranks the private case but we can't order it:
- a class or case after it in the same `open` (such as the `S54` manifest line);
- another DLL sharing the path;
- an `open type` where we pick the wrong type;
- possibly `rec` modules.

The author measured no loss over 26,729 gate answers. I expect the same or less here, but it must be measured.

**What stays wrong:** pattern variables under a private-case head, where the name was earlier a parameterised active pattern. F# rejects those programs, and `main` has the same fault. Say so in the PR.

**4. Test.** Resolve each file twice, with the names present and with them emptied. Then require:
- equal definitions, exports, opaque binders and ranges;
- every differing resolution goes from an answer to `Deferred`;
- the same for inferred types and members.

Run it over both existing grids' programs (reuse `case_beside_pattern_grid`'s generator, without a manifest), random programs with two DLLs in both orders, and the project corpus. `private_case_open_grid` then shows that the issue's `Hd`, `Hd ()` and earlier value are fixed. The issue's "done when" names `loses_its_name`, which isn't on `main`. On the #1981 grids branch, #2104 appears only in a comment in `own_module_contest_grid`, so its manifest lines need updating.

**5. Findings.** "Main is right" is codex's check for 3.1, 3.2 and 4.1, and my reading for 4.2 and 4.3.

| Finding | Origin | With the new rule |
|---|---|---|
| 3.1 `Some34 (Other 1)` | Created for private cases. Older on `main` where a public case collides with the active pattern. | Private: gone. Public: remains, file it. |
| 3.2 `open type N.Token`, arguments | Older fault exposed: `main` opens the wrong one of two types. The wrong binder is new. | Gone; the head may lose its answer. Public unions stay wrong, as on `main`. |
| 3.3 manifest keys | Test only | Goes with that grid. |
| 4.1 `Quoted.Length` | Same older fault. The jump to the module is new. | No wrong answer; the local head may be lost. |
| 4.2 obsolete case beside a value | Created: the scan stops at the demoted value. F# rejects this program. | Gone; `main`'s walk is unchanged. |
| 4.3 quotation binder | Created by `unread_args`; needs no private case. | Gone; `main` walks the quotation. |

**File separately:** `open type` with two types at one path, and nested heads under a withheld active pattern.

**Process:** this deletes the table entries and declines the argument claims, so it looks like the "narrower claim" that allows a restart. The rule's trigger is a real defect at round 5, though, and this branch is at round 4, so whether to restart now is your call.
