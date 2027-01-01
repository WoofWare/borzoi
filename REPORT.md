# #1254 step 5: find-references over every symbol set

## The claim

Written before building. In a project go-to-definition answers over its symbol
sets (step 4's rule: refused only for undecided names, the sets tried,
`LangVersion` trusted), find-references answers:

- **a list of uses** only where every set reads the code at the cursor, every
  set names the same target, and every set finds exactly the same set of
  uses. That list is then the uses a server told the real symbols gives,
  whatever they are, since every assignment is one of the sets.
- **otherwise, where every set names the same target:** the error
  `RequestFailed`, whose `data` carries the union of the uses every set found.
  Each carried location is a use under at least one set, and no use under any
  set is left out. So a use only some sets have, or in code one set skips,
  makes the answer this error, never a silent omission.
- **otherwise, where the sets name different targets, or the cursor is on a
  directive's line or in code some set skips:** the same kind of error, with
  no uses, since there is no one target to carry uses of.
- **unchanged:** where the first set can't be read, the project isn't served
  over sets, or the file is a signature file, the single-file fallback answers
  as today; and a cursor on a possible named-argument label, or on a name some
  set can't identify, keeps today's refusal.

**Cost:** as step 4. The first set goes through the ordinary entry, every
other folds over its env (`fold_over`), and the whole project is folded at
most once per set, with at most 32 sets.

## Where it stands

Branch `claude/references-over-symbol-sets-1254`, one commit (60c2e971)
straight on `origin/main` 822ce008, where step 4 merged as #2593. The
rebase was clean. Product code: 520 lines added, 52 removed. An independent
adversarial review ran and its findings are fixed or answered (below).
Ready for its first Codex round.

Checked on 60c2e971: fmt, workspace and featureless Clippy, strict
rustdoc, the 4 `symbol_sets_references` tests, all 53 integration and 21
unit tests whose names hold `references`. The full gate and the
whole-project corpus gate (all eight steps) passed on d8dd4664, the same
change on step 4's 7c032699. I haven't rerun them since: the rebase changed
nothing of step 5, and main's new commits are the ones CI ran.

**Step 4's last rounds, taken over:**
- The directive is asked about once, before the loop
  (`references.rs:588`). The narrower `LocatedFile::reads` came with the
  rebase and only answers whether an `#if` skips the code (`:650`).
- Each counter counts only what the fallback can't give. `lists` counts
  lists that reach another file; `differ` and `no_target` count only
  errors the sets give. All three fall to 0 with the sets off.

**Fitting in with #175:** the reason is a value, not text.
`UsesUnknown::UsesDifferBySymbols { found: Vec<Location> }` carries the
uses, and `server.rs` builds the message (`refusal()`) and the `data`
(`found`) from it only when it sends. Whichever lands second can join it
with #175's reason into one answer that carries both sets of uses.

- `UsesUnknown::UsesDifferBySymbols { found }`, with `found` in the
  `RequestFailed` error's `data`, and `TargetDiffersBySymbols`, with none.
- `references_over_symbol_sets` (`handlers/references.rs`) runs where the
  project's own fold is refused. It folds the whole project per set: the
  first through `project_resolution_under` (the ordinary entry; a
  retryable env leaves the sets, as definition does), the rest through
  `project_resolution_over` (over the first's env), with inference where
  the cursor may name a member. Each set's answer is its fold's
  (`answer_in_fold`, split from `project_references` unchanged). Targets
  are compared as `Target`: a declaration's path and range, or a handle
  in the same env.
- `fold_set_over` (`file_folds.rs`) is step 4's cache-or-`fold_over` body,
  now shared by definition's per-file folds and references' whole-project
  ones.

Tests (`symbol_sets_references.rs`):
- At every position of 24 generated two-file projects (declarations under
  `NET8_0`/`TRACE`, uses some under `#if`), against servers told each of
  the 4 assignments: a list equals every told server's list. An error with
  uses carries exactly their union, and the lists do differ. Reached: 16
  cross-file lists, 38 errors with uses, 1,808 with no target. 17 s.
- Fixed: a use under `TRACE` only (error, 3 uses); a cursor in code
  `NET8_0` skips (no target); a use naming a different declaration in each
  set (no target).
- `server.rs`: the error's message and that `data` holds the uses.

Undo checks, each fails a test: only the last set's uses carried
(generative); differing uses answered as a list (generative and fixed);
no check for code a set skips (fixed); no target comparison (the
differing-declaration case, added for this after the undo first failed
nothing: the generative oracle's union can't see it).

## The sets switched off (on 60c2e971)

With `symbol_sets_for` returning `None` at once, every test whose name
holds `symbol_sets_` (step 4's and step 5's), and the unit tests of
definition and references:

- Fail: all four `symbol_sets_references` tests (counters `lists`,
  `differ`, `no_target` all 0), and, as on step 4, every other
  `symbol_sets_*` test but one, and definition's 3 set tests.
- Pass, by design:
  - step 4's `hover_explains_where_definition_tries_no_set` (about files
    where no set is tried);
  - `server::tests::a_references_error_over_symbol_sets_carries_the_uses_found`
    (how an error value is sent, not a request);
  - the other 46 unit tests whose names hold `references` or
    `handlers::definition`, which are about neither the sets nor this
    change.

## The independent review (on 11f706cc)

It found no list a told server wouldn't give, and no use left out of
`found`. What it found, and what I did:

1. **Dedup of `found` quadratic** (`Vec::contains` per use per set): now a
   `HashSet` beside the list. A cost fix; no test sees it.
2. **A set that finds nothing at the cursor passed its "not served" answer
   on, and the handler then ran the single-file analysis**, which could
   list uses without the other sets. The reviewer couldn't build an input
   for it, and neither could 24 generated cases. Now that set's reason is
   the error, and once a set has answered, a later set that can't be read
   or located is `TargetDiffersBySymbols`, never `None`. So the single-file
   analysis never answers once the sets are tried. Undo: nothing fails. It
   is a guard with no test, said so here.
3. **A target with no declaration anchor compared by per-fold `ItemId`**:
   now `Target::Unanchored`, the same as nothing. The reviewer judged it
   unreachable (`ExportDef::Opaque` commits no use). No test.
4. **A set's label or "can't identify" answer ends the request** before
   later sets are compared: a differing later set gets that error rather
   than `TargetDiffersBySymbols`. Kept: it is still an error, as the claim
   says.
5. **Test gaps**: the generated test now picks `include_declaration` per
   case (it only had `true`). Still not generated: locals, types, members
   read by inference, referenced-assembly targets, many uses. Lists are
   compared as sets; a list keeps the first set's order.

Clippy also refused `project_resolution_over`'s 8 arguments: the first
set and its fold are one pair now.

## Plan

Built on `claude/definition-over-symbol-sets-rebuilt-1254` (step 4), on the
extraction. Branch: `claude/references-over-symbol-sets-1254`.

- `UsesUnknown::Incomplete { found }`, sent as `RequestFailed` with the
  locations in `data`.
- `project_references`, where the project's own fold is refused, tries the
  sets: one `ProjectFold` per set, the first by the ordinary entry, the rest
  over its env, each with inference where the target may be a member.
- The cursor's target in each set compared as step 4 compares definitions;
  each set's uses compared as a set of locations.
- Tests: generated projects, at every position, every answer held to servers
  told each assignment. A list equals every told server's list; an error's
  uses are the union of the told servers' lists. Plus fixed cases: a use only
  under one name, and code one set skips.
