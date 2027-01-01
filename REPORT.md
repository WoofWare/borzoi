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

Branch `claude/references-over-symbol-sets-1254`, one commit (d8dd4664) on
step 4's final 7c032699 (on main 3605cf15). The rebase was clean, and it
brings round 6's narrower `reads` with it: step 5 already asks about the
directive line once, before its loop. Product code: 520 lines added, 52
removed. An independent adversarial review ran and its findings are fixed
or answered (below). The full gate passed on d8dd4664: fmt, workspace Clippy, strict
rustdoc, every test of `borzoi` (1,284 unit, 856 integration),
`borzoi-oracle-harness` and `borzoi-corpus-diff`, and the `lsp` sweeps. The whole-project corpus gate passed too: all eight steps. Four of them (`existence-index`,
`restore-cone`, `xml-doc-source`, `project-load`) ran twice, because the
disk filled up during the first run. They passed on the second, after I
deleted the build's incremental cache. No Codex round yet.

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

## The sets switched off

With `symbol_sets_for` returning `None` at once:

- All four `symbol_sets_references` tests fail. The generated test's
  counters all fall to 0: `lists` (a list reaching another file, which the
  single-file analysis can't give), `differ` and `no_target` (only the sets
  give those errors).
- `server::tests::a_references_error_over_symbol_sets_carries_the_uses_found`
  still passes, by design: it tests how an error value is sent (message,
  `data`), not a request.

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
