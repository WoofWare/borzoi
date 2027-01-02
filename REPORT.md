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
  Each carried location is a use some set's answer lists, and none any set's
  answer lists is left out. So a use only some sets find, or in code one
  set skips, makes the answer this error, never a silent omission. (Amended
  in round 1: a set's own answer can leave out a use it can't tell, as the
  filter for argument labels does in `(f) (a = 1)`, sets or not, so the
  error promises the uses found, not every use.)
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

Branch `claude/references-over-symbol-sets-1254`, one commit (86842964)
on main 822ce008, **unchanged since round 2**. Round 3 proposes a new rule
for when two sets name one symbol. I haven't built it: my stress test of it
is below, and it is a structural redesign mid-review, which CLAUDE.md says
needs an independent design review first (see the end of the next
section).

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

## Parked until the independent design review

Parked at 86842964 (2 January). An independent reviewer gets the code, the
three rounds and this report after the quota resets on 6 January. They
pick the sample for the cost count; the large count isn't run.

**For the reviewer:** the user has decided that find-references takes the
solution as its scope (#175). That change and this one meet in the same
handler (`handlers/references.rs`, `project_references` and the response's
error), and #175 lands first. This one will then be rebased onto it and
join the two reasons into one answer: `UsesDifferBySymbols` is a value for
that reason.

## Codex round 3 (on 79a851d3): the rule, before I build it

Findings: `static member P` with `()` only under `TRACE` (property or
method, both `DefKind::Member`); `module` then `A` or `B` by an `#if`, then
a shared `let x` (same holder kinds and starts, other names). Both get past
round 2's feature comparison. The proposed rule: two sets name the same
source symbol only if the name has the same file and range, its holders
have the same kinds and starts, and no directive line stands inside its own
declaration or inside the head of any holder.

I looked for a hole and found none that breaks it. What building it needs
to pin down:

1. **Where a head ends.** It has to run to the start of the holder's first
   content, not to the end of its name. `type T =`, then `| A` under
   `#if TRACE` or `{ A: int }` under `#else`: the directives sit between
   the head and the first case or field. So a head is [holder start, start
   of its first content child).
2. **Checked in each set's own parse.** A node's start can differ by set:
   with `#if TRACE` / `[<Literal>]` / `#endif` / `let x = 1`, under `TRACE`
   the binding starts at the attribute and holds the `#endif`; under the
   other it starts at `let` and holds none. The answer is "same" only if
   every set's parse shows no directive.
3. **Holders that aren't declarations** (`if`, `match`, a lambda, an
   application) have no head I can place. Per "anything you can't place
   counts as inside", their whole prefix before the child holding the name
   counts. A local in an `else` branch whose `then` branch holds an `#if`
   then loses its list.
4. **A type as the target.** "Up to the `=`" is said for `let`s. After a
   type's `=`, a directive can make it a union or a record or an
   abbreviation. I'd take the whole type declaration, unless F# counts
   those as one symbol.
5. **Earlier siblings** (a directive in module contents before the
   declaration) are rightly left out. A directive there that moves the
   declaration into another holder changes the holder chain, which is
   compared. I found no way for it to change which symbol is declared while
   leaving the chain, the declaration and the heads alone.
6. **The file's own head** runs from byte 0 to its first declaration. An
   `#if` before that (`#if INTERACTIVE` around `#r` lines, or a namespace
   chosen by `#if`) makes every symbol of the file differ. That is where I
   expect most of the cost.

**F# as the judge** is available: `fcs-dump uses-project` under each set's
defines. The generator would compare the symbol at the name (full name,
kind, declaration range) between the sets, with a directive at each token
boundary of a declaration and its holders' heads.

**Cost.** Counting lists before and after over step 4's table means
find-references at every position of those projects, twice. That is a
large run for this week's quota. I'd like you to confirm it, or name a
smaller sample.

**Process.** Round 3's findings chain to round 2's fix, and the answer is
a structural redesign mid-review. CLAUDE.md says to stop there and ask for
an independent design review that hasn't seen my reasoning. You've asked
for no subagents, so that review is yours to arrange, or to waive. I've
built nothing; the branch is still 86842964.

## Codex round 2 (on 6fcb7488)

1. **P2: a source target was compared by file and range alone.** With
   `#if TRACE` choosing `let f` or `let` before a shared `x = 1`, `x` is a
   parameter under one set and a value under the other, and the two were
   "the same". `Target::Source` now also holds the definition's `DefKind`
   and its holders: each syntax node from the name out to the file, as
   (kind, start). Two targets are the same only if all of that agrees. A
   declaration whose kind can't be read is the same as nothing.
   - Fixed test `a_name_of_another_kind_in_each_set_names_no_target`, over
     two shapes in `KIND_SHAPES`: parameter or value (`let f` / `let` before
     `x = 1`) and function or value (`g` with or without `()` under `TRACE`).
     Both answer `TargetDiffersBySymbols`. Undo, comparing by range alone:
     fails with `UsesDifferBySymbols`. Undoing only the kind, or only the
     holders, still passes: each alone tells both shapes apart.
   - Generator: a case may end its first file with one of those shapes. At
     the shared name, the answer must be an error other than
     `UsesDifferBySymbols`, and `kind_changes` counts where it is
     `TargetDiffersBySymbols` (11 in the 24 cases; asserted > 0).
     Cross-file `lists` went from 10 to 4. That comes from the new draws:
     without the holder comparison it is also 4.
   - Not in the generator: member, union case, field. Those kinds need a
     shared line inside a type. I didn't find a shape that stays one line
     and parses both ways cheaply, and the kind comparison covers them the
     same way.
   - **Go-to-definition (step 4) is fine as it is.** `Found::same_target`
     compares an in-file answer by URI and range alone, and that is all it
     sends: at a name that is a parameter under one set and a value under
     another, every told server answers that same location.
2. **P3: the counters were dropped when the sets disagreed.**
   `ReferencesAnswer` now holds `files_scanned` and `resolutions_scanned`
   beside the result (`scan: Result<Vec<Location>, UsesUnknown>`), and the
   span records them whatever the result is. Over sets they are the sums
   (`Tally`). As before, no test reads these trace fields.

**Sets off on 86842964:** all 7 `symbol_sets_references` tests fail, and
every counter (`lists`, `differ`, `no_target`, `kind_changes`) falls to 0.
`kind_changes` first counted positions reached, so it stayed at 11 with the
sets off; now it counts only the sets' answer there.

Checks on 86842964: fmt, workspace and featureless Clippy, strict rustdoc,
the 7 `symbol_sets_references` tests, 56 integration and 21 unit tests whose
names hold `references`.

## Codex round 1 (on 0a6719c1)

1. **P2: the error promised every use.** It now promises the uses found.
   I went through every sentence the change sends a client and matched
   each to the code:
   - `UsesDifferBySymbols`: "Under every way it may define them this
     position names the same symbol, but the uses found for it differ …
     can't tell which are the build's. The N uses found under any of them
     are in this error's data." (`Target::same`, the `differ` flag,
     `found`.)
   - `TargetDiffersBySymbols`: "… can't tell that this position names the
     same symbol under every way it may define them: it names different
     symbols, is in code or on a directive's line that some of them skip,
     or can't be identified under some of them." Those are its four
     routes: the target comparison, `reads` and the directive check, and a
     set with no list. It used to say "names different symbols, or no
     code" only.
   - **A set's own reason was passed on when it described only that set.**
     The first set's "no definition available" went out though the
     other set named a symbol. Now a set's reason is the answer only where
     every set gives the same one. Different reasons, or a list under some
     sets and a reason under others, give `TargetDiffersBySymbols`. Tests:
     `a_name_only_one_set_identifies_names_no_target` (declared only under
     `NET8_0`) and `a_reason_every_set_gives_is_the_answer`. Undo: passing
     on the first set's reason fails the first; never passing one on fails
     the second; a list after a reason fails the first.
   - Carrying a fold's own reason along: no fold's answer says it left a
     use out. The label filter drops it silently (`collect_locations`,
     here and in ordinary projects), so there is no reason to carry yet.
     #175's reason and this one are both values (`UsesUnknown`), to be
     joined by whichever lands second.
   - The plan and a comment in `server.rs` made the same promise; both
     now say what holds.
2. **P2: the deferral sentence.** It now reads: "falling back to
   single-file analysis: hover won't see other files in this project or
   its referenced assemblies, and go-to-definition and find-references see
   them only where every way the build may define the project's `#if`
   names gives the same answer". The field is `tries_symbol_sets`, for
   both requests.
3. **P3: the counters.** `files_scanned`, `resolutions_scanned` and the
   label costs are now the sums over the folds (`Tally`). These are trace
   fields, and no test reads them, in this change or before it.

Checks on 85fa871d: fmt, workspace and featureless Clippy, strict rustdoc,
the 6 `symbol_sets_references` tests, all 55 integration tests whose names
hold `references`, 68 unit tests (`references`, `project_deferral`).
**Sets off:** all 6 `symbol_sets_references` tests fail. The new
`a_reason_every_set_gives_is_the_answer` passed at first, because the
single-file analysis gives the same kind of reason. Its cursor's file now
reads `NET8_0`, so the fallback says `UndecidedDefines` and the test fails
with the sets off. The full gate hasn't been rerun since d8dd4664.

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
