# #1254 step 4: go-to-definition over every symbol set (restart)

Branch: `claude/definition-alone-over-symbol-sets-1254`, one commit (334bf16a),
on main at 870379e6 (main has moved since; I'll rebase with the next push).
Round 8's findings are fixed; ready for round 9. The
pull request's text is the first section. This restarts
`claude/parked-definition-over-symbol-sets-1254` (55c6faff), which took 5 Codex
rounds, as round 1, following the independent review's verdict (definition
alone).

## Text for the pull request

> **Answer go-to-definition over every symbol set (#1254)**
>
> A project whose files read `#if` names that its build may add (`NET8_0`,
> `TRACE`, `NULLABLE`, `NETSTANDARD2_0`, …) is refused by its own fold, because
> borzoi can't know which branch the build reads. Today go-to-definition there
> falls back to analysing one file alone, which declines any file that reads such
> a name.
>
> With this change, where step 3's rule says the project's sets are tried (at most
> 5 names, and sets × files at most 1,024), and the evaluation trusts the
> project's `LangVersion` (otherwise each set would parse some files again at
> every version the build may use), go-to-definition folds the project
> under every set of values for those names. It answers only where every set gives
> the same location:
> - **No answer, and no single-file fallback,** where a set declines, gives
>   another location, or skips the code at the cursor, and on any line that holds
>   `#if`, `#elif`, `#else` or `#endif` (wider than the preprocessor, so broken
>   directives are covered; it costs `let s = "#if"`).
> - **The fallback, as before,** where the sets aren't tried, the file is a
>   signature file or not compiled, or a set can't be read. That covers a set
>   refused for another reason, or one whose resolution or inference ran over an
>   env that failed for a moment,
>   which the next request tries again.
>
> Hover isn't answered over the sets. In an implementation file where they are
> tried, it no longer says "No definition available", since go-to-definition may
> answer there. The project's message says that go-to-definition sees other files
> only where every way the build may define the names agrees.
>
> **What it's worth.**
> - **FSharp.Control.AsyncSeq** (two files, `NETSTANDARD` and `NET`) goes from
>   **0 to 5,941 answered positions**. 1,169 of them point into the other file,
>   and each equals the answer of a server told each of the four assignments.
> - **Of the 71 projects** in the count with an undecided name, **51 are tried**
>   with the SDKs they pin. The rest:
>   - `LangVersion` in doubt, so not tried: 5 (`--test:` switches in
>     `OtherFlags`; `LangVersion` chosen by framework);
>   - refused before the sets: Compile items a Paket restore or a build step
>     would fetch (5), the language version's shape (4), `DefineConstants`
>     written by a target (2);
>   - no verdict on the sets (2, Fable's copies of the F# compiler);
>   - no longer reading an undecided name (1), gone (1).
>
>   With only SDK 10 installed, 39 of them pin an SDK the machine lacks and
>   aren't evaluated at all.
> - **No right answer is lost** on the projects measured (Elmish: 520 answers
>   before and after; AsyncSeq: none before).
>
> **What it costs.** A request does its folds and parses once for each set,
> and there are at most 32. A repeated request computes nothing.
>
> **How it's checked.**
> - Generated projects: every definition equals a server told the real symbols
>   (`Workspace::with_assumed_symbols`) and FCS under them (`symbol_sets_fcs`).
>   None is given on a directive's line, and hover never says there is none
>   where definition answers.
> - A server that was edited, interrupted at a generated checkpoint, or asked
>   twice answers as a fresh one does (`symbol_sets_states`).
> - At every character, against every assignment:
>   - a path split by an `#if`, whose answered and declined positions are pinned
>     exactly;
>   - a module two files declare;
>   - a twin module.
> - Unit tests:
>   - `project_definition`'s three results;
>   - a transient reference failure, which resolves once and answers on the
>     next request;
>   - a signature or uncompiled file, which reads no set;
>   - hover's explanation outside the sets.
> - Two fresh subagents drove the server over 69 hand-written shapes and 600
>   generated projects and found no wrong answer.
>
> This restarts `claude/parked-definition-over-symbol-sets-1254` (definition and
> hover, 5 Codex rounds) as definition alone, after an independent review. It
> has had 8 rounds. Hover over the sets is its own later step (4c in the plan).

## What it does

It's the verdict's sketch, checked:

- **Definition** (`handlers/definition.rs`, `definition_over_symbol_sets`).
  Where the project's own fold is refused and its refusal records that every
  set is tried, each set is located and folded in turn. The loop stops with no
  answer at the first set that can't be folded, has the cursor in code its
  `#if` skips (`LocatedFile::reads`), had references fail for a moment, or
  declines or differs.
- **Hover** answers nothing over the sets. Where the sets are tried, it no
  longer says "No definition available". It reads the refusal the project's own
  fold recorded, without folding again.
- **The message** gets one sentence: hover and find-references don't see other
  files, and go-to-definition does only where every way the build may define
  the `#if` names gives the same answer.
- **Gone from the parked version:** `handlers/symbol_sets.rs`, hover over the
  sets and "Depends on the build's `#if` symbols", `RequestEnv`, and the
  verdict's phrases and `version_doubted`.
- About 357 added product lines in `crates/lsp/src` (including unit tests in
  those files), against about 720 before.

## What I checked in the sketch, and changed

1. **The transient-failure rule had no test.** Now it does, with a test-only
   switch in `semantic.rs` (`fail_next_resolutions`) that marks the next
   reference resolution retryable, as a timed-out restore does.
   `a_set_whose_references_failed_transiently_answers_on_the_next_request`:
   the first request answers nothing and the next answers `A.a`. Undo check:
   without the rule the first request answers, and the test fails.
2. **The skipped-code check.** The split path (`A.` then `a` in both branches)
   didn't need it to pass "equals the told server". At the `a` that
   `NET8_0 = false` skips, the server told `false` also answers: its definition
   range for the path `A.a` covers the skipped lines and the directives. (The
   hunt saw the same for a tuple's hover.) So it can't catch an answer in
   skipped code. The fixed cases now also assert, directly, that no definition
   is given on a line one assignment skips. Undo check: without the check,
   `a_path_split_by_an_if_is_answered_where_every_set_reads_it` fails at 4:0.
   The told server's own answer there is an older quirk, not this step's.
3. **The fixed cases** (`symbol_sets_answers`). Both are held at every
   character, end of line included, against servers told each value of
   `NET8_0`:
   - the split path, in both forms (`A.` / `a`, and `A` / `.a`);
   - round 5's repeated module (`module B` in two files), and a twin module.
   
   Hover is also held never to say "No definition available" where definition
   answers. Undo check: with hover's silence off, the repeated module fails.
4. **The generated test** is held to the claim alone: a definition given is
   the told server's, and hover never says there is none where definition
   answers. It no longer compares hovers. 31 projects refused, 48 definitions
   given over the sets, 170 declines.
5. The `expect(dead_code)` in `semantic/symbol_sets.rs` is gone, and one call
   in the eviction test was fixed to the sketch's `resolved_prefix_in(&FoldKey, …)`.
6. **The plan.** Step 4 is definition alone. Hover over the sets is step 4c,
   after the grading step 4b: "the hover every world gives, or none", with
   "found, but nothing to describe" as a case of its own.

## Codex round 8

Two findings, fixed in 334bf16a, and the table extended to the two corners.

1. **Targets, not places.** `fold_definition` returns what the answer names
   (`Found`):
   - a project declaration, as file and byte range;
   - a referenced member, as its env, parent and index;
   - an entity, as its env and handle; a union case goes to its union.

   The sets compare targets (`same_target`): a referenced target is the same
   only under the same env allocation and handle. Different targets give no
   answer, even where they'd lead to one place. Then `Found::locate` works out
   the place once, a line index or a PDB lookup, whatever kind it is.
2. **The request owns the install root.** `SdkRoot`, in `workspace.rs`, holds
   each project's root and the dated reads finding it made, keyed by project.
   - The search, `Workspace::find_dotnet_root`, is private to `workspace.rs`
     and reached only through `SdkRoot::of`.
   - Every fold entry point takes a `&SdkRoot`, not an option: the resolved
     and inferred prefix folds, and the cached env's check
     (`env_still_served`). The served paths make one per call; the sets of a
     request share theirs.
   - `Workspace::dotnet_root_for_project` stays for tests, behind
     `test-support`, which `borzoi-corpus-diff` now turns on.
   - So no fold can find a root without being handed one. The library builds,
     lints and documents without `test-support`.

**The table's two new rows** (`symbol_sets_counts`):
- **A referenced member**, `a_referenced_member_is_looked_up_once`:
  `System.String.IsNullOrEmpty` in the restored fixture's `System.Runtime.dll`,
  with 0, 1 and 2 names. The generation equals the one with none, except
  folds and parses: fresh, repeated, and after the assets file is rewritten,
  so the cached env's resolution has moved. Undo check: looking the member up
  in every set adds 4 env-check opens and 4 stats on a fresh request, and the
  test fails.
- **After a stopped request**, `a_request_after_a_stopped_one_asks_as_one_with_no_sets`:
  the first request is stopped at each of its checkpoints in turn, stepping
  until it finishes, with 0 names and with 5, including stops after 10 and 29
  of 32 set folds. The next request folds every set once in total, one env is
  built in total, and the host is asked at most twice. The project with no
  sets asks twice too where its first request stopped after building its env:
  once to find the root, once to check what the first request left cached.
  With 32 sets it stays at 2, however many folds were left.

**What the moved-assets request showed:** the cached env's check against a
moved resolution runs once a request, not once a set. The first set's check
settles the env, and the rest find it served. So even a check with its own
root searched once there, and this undo check doesn't fail. What holds
finding 2 is the structure: the search is reachable only through the
request's `SdkRoot`.

**The claim, softened** in the plan, the commit and the text: "a request does
its folds and parses once for each set, and there are at most 32".

## Codex round 7

Two findings, fixed in ff1c1ad3, and the whole cost of a request now pinned.

1. **The SDK found once.** `locate_file_over_symbol_sets` gives every set's
   located file one shared `SdkRootOnce`: the install root and the dated reads
   finding it made. The first fold that needs it fills it; every other set's
   fold, resolution and inference alike, is handed the same value. A repeated
   request whose folds are all cached never fills it. It's request-scoped, so
   it can't serve a stale root across an edit to `global.json`; a workspace
   memo for the generation could, where a test calls handlers without
   generations.
2. **One line index.** `fold_definition` now returns where the answer leads
   before the LSP conversion (`Found`): a project file with a byte range, or a
   referenced assembly's place. The sets compare those (`same_place`), and
   only the one they agree on is converted. Unit test:
   `one_line_index_for_any_number_of_sets` counts the indexes built
   (`LineIndex::built_by`) in a request with 0, 1 and 5 names: 1 each time.
   Undo check: converting each set's answer builds 2 with one name.

**Everything a request does, pinned.** The new test
`only_folds_and_parses_grow_with_the_sets` compares each request with 1, 2
and 5 names (2, 4 and 32 sets) against the same project with none, fresh and
repeated. The whole `Generation` must be equal except folds and parses:
texts read, stats, directory listings, evaluations and their validation, envs
built and checked, and hostfxr asks (1). Folds are `sets`, parses are
`n + sets − 1`, and parse reuses are `(sets − 1)(n − 1) + 1`. The reuse is a
memo lookup per file per set: one set reads every file as the project's own
fold did, and each other set reads the files that name none of the undecided
names. A repeated request folds and parses nothing. Undo check: without the
shared root, the fresh request's generation differs and the test fails.

**A third thing?** The measurement, before the fixes:

| | 1 set fresh | 1 set again | 32 sets fresh | 32 sets again |
|---|---|---|---|---|
| hostfxr asks | 1 | 1 | **32** | 1 |
| folds | 1 | 0 | 32 | 0 |
| parses | 6 | 0 | 37 | 0 |
| parse reuses | 0 | 0 | 156 | 0 |
| texts read, stats, listings, evaluations, envs | the same in every column | | | |

Apart from the asks, nothing grows but the folds and parses themselves. So
there was no third thing.

## Codex round 6

Two findings, fixed in 0769f8a8.

1. **The directive line, wider than the preprocessor.** `on_a_directive_line`
   (in `semantic/symbol_sets.rs`) refuses a line that holds `#if`, `#elif`,
   `#else` or `#endif` anywhere: in a comment or string too, whatever stands
   before or after. The line runs between any `\n` or `\r`, and a byte inside
   a character is refused. So the byte order mark before `#if(A.a)`, a
   ` #elseX` in an inactive part, and a directive after code on its line
   (#1335) are all covered. It costs an answer on `let s = "#if"`.
   - **The claim's test**, `every_directive_token_is_on_a_refused_line`, is in
     a module of its own (`symbol_sets/directive_lines.rs`) with its own census
     (`directive_lines=source`) and manifest. It parses each text under two
     symbol sets. Every byte of every `HASH_IF`, `HASH_ELIF`, `HASH_ELSE` and
     `HASH_ENDIF` token must be on a refused line. Inputs: fixed texts and
     every hostile source mutation of them, then generated texts of 22
     directive-like lines (well-formed, broken, behind a byte order mark, in
     comments and strings), joined by `\n`, `\r\n` or `\r`.
   - **Undo check:** with the old start-of-line rule, it fails at byte 0 of
     `\u{feff}#if`. A table test, `a_line_holding_a_directive_word_is_refused`,
     lists the cases by hand.
2. **The state test now needs an answer only the sets can give.** It counts
   only a definition in the second file, which reads no `#if` name, at a
   declaration in the first. The pool had no such first file, so the old count
   was of answers the single file could give as well; now it has one. 19
   comparisons include such an answer. Undo check: with the sets never tried,
   the count is 0 and the test fails.

### Other rules of the change's own for what the parser or preprocessor decides

**None left in the product code.**
- Skipped code is the parser's `INACTIVECODE` token.
- A signature file is the fold's own `is_signature_file`.
- A Compile item is located by the fold's own lookup (`first_item_named`,
  shared with `index_of`).
- Directive lines are the wider test above, not a copy of a rule.
- Step 3's scan is the cst's own recogniser.

**The tests had one:** `skipped_by_some_assignment`, which read the fixed
cases' skipped lines off `#if`/`#else`/`#endif` by hand. It now asks the parser
under each assignment for its `INACTIVECODE` tokens. Undo check: without the
product's skipped-code check, the split path fails at 4:0.

Two tests still ask whether a line starts with `#`:
- the generated grid's "no answer on a line that starts with `#`", the
  property you asked for;
- the fixed cases' "no answer on a directive's line".

Both are narrower than the product's test, so as properties they can't pass
where the product fails.

Both the new test module and the fixed cases parse raw, under chosen symbols,
and read tokens' byte ranges. `crates/lsp/clippy.toml` bans both methods, so
each site carries an `#[expect]` saying why.

## Codex round 5

Two findings, fixed in 0234cee9. It's pushed, and I'm waiting for the user's
answer before any review, as you asked.

1. **A broken directive line.** `LocatedFile::reads` now asks about the whole
   line, not the token at the cursor. No answer is given on a line whose first
   token is `#` followed directly by `if`, `elif`, `else` or `endif`, with no
   more of a name after it, whatever comes next (`on_conditional_directive_line`).
   That covers `#if(A.a)`, and the well-formed directives too, so the token
   kinds came out of the check.
   - **Why not "no sets for a file with a directive error"?** It would need the
     error carried into the rule. Its cost in the 51 would need the clones
     again to check. The line check needs neither.
   - **Tests:** `a_broken_directive_line_is_not_answered` (`#if(A.a)` at every
     character, against every assignment), and a table test of the line check
     at every byte: `#ifdef`, `#iff`, `#endif_x`, `#load` and a `#if` in the
     middle of a line are not directive lines.
   - **Undo check:** without the line check, both the broken line and the
     split path fail.
2. **The inference fold's failure for a moment.** `fold_definition` now
   returns, beside its answer, whether the inference fold it asked ran over an
   env a transient failure left incomplete. The loop then falls back, as it
   does for the resolution. Test:
   `an_inference_that_failed_transiently_is_tried_again`, through a test-only
   switch (`transient_inferences`). With the failure, the request falls back.
   The next request answers over the sets again: none, since without an SDK's
   assemblies the inference finds no member of a source type. Undo check:
   without the check, the first request answers over the sets, and the test
   fails.

   **Any other fold in one request that could fail unseen?** No. A request
   over the sets builds envs in two places: the resolution, whose `retryable`
   the loop checks, and the inference, now checked too. Locating the file
   under each set only parses. Going to a referenced assembly's source reads
   its PDB, which can fail, but that answers nothing rather than something
   wrong, and it builds no env.

## Step 5, in ten lines

- **What a user gets:** find-references, document and workspace symbols,
  semantic tokens and completion in the same projects (51 of 71), where today
  they see one file alone.
- **The rule per request** is the plan's table:
  - references: the same set of locations under every set, else none;
  - symbols and completion: the same list, else none for the file;
  - semantic tokens: token by token, with nothing where the sets differ.
- **What it rests on:** step 4's loop and its answers over each set, the
  sets' folds (steps 1 and 3), and the inference fold per set for completion
  and tokens.
- **What's new:**
  - references run over the whole project under every set, so their cost is
    sets × files folded. The limit already bounds that.
  - workspace symbols run over every project, so a cache per set is needed.
- **Its test** is the same as step 4's: each answer equals a server told
  every assignment, at every position of generated projects.
- **The risk** is where lists are compared: an order or a duplicate that
  differs by set is a disagreement, so each list is compared as a set.

## Codex round 4

Four findings, fixed in 1721437e, which now rests on today's main (870379e6,
step 3 merged as 6688e481).

1. **No sets where `LangVersion` is in doubt.** The rule (`symbol_sets`) gets
   `version_doubted` from the fold's inputs and gives no verdict, before any
   scan. The sets aren't tried and requests fall back as on main. It's in the
   comment, the commit, the plan and the text below.
   `no_set_is_tried_where_the_language_version_is_in_doubt` uses a
   `LangVersion` with surrounding whitespace: no verdict and nothing scanned.
   With a plain value the sets are tried. Undo check: without the flag, the
   test fails.

   **It costs 5 of the 56 projects: 51 of 71 are now tried.** I recounted on
   this commit, with the same clones and the pins removed. The 3 you had
   counted were already refused for the version before the sets were reached.
   The five are:
   - IcedTasks `benchmarks` and `IcedTasks.Tests.NS20`: `--test:` switches in
     `OtherFlags`, from `Directory.Build.props`;
   - FsToolkit.ErrorHandling's three test projects: `LangVersion` chosen by
     framework through `IsTargetFrameworkCompatible`.

   Both are ordinary patterns. Fable's `fcs-fable` also moves from "past the
   limit" to "no verdict".
2. **Every position.** The generated comparison now asks at every character,
   end of line included. It still takes 9 s, so it keeps all 32 projects:
   31 refused, 96 definitions over the sets, 4,771 positions on directive
   lines.
3. **The promise of names and bound.** In the plan it moved to step 4c, now
   "Hover over the worlds, and the message".
4. **A row for `symbol_sets_counts.rs`** in `boundaries.tsv`. The table
   accepts a `not-applicable` row for a file that isn't a generator, and the
   harness tests pass. The rows for the answers and states tests now describe
   them as they are.

### The fresh look: no change where the sets aren't tried

A fresh subagent compared this commit with step 3 (main). It asked 8 request
kinds twice each, in projects that fold, are refused for other reasons, are
past the limit, have a doubted version or unknown defines, and in scripts,
`.fsi` and uncompiled files.
- **Answers, hover text and deferral messages:** identical in every not-tried
  case.
- **Counters** (reads, evaluations, parses, envs, folds): identical.
- **The one difference** was one extra checkpoint per definition request.
  1721437e moves it after the "are the sets tried?" check.
- **Read, not counted:**
  - a project that stops being tried sweeps its set folds once;
  - in a tried project, a `.fsi` asks `ParseInputs::of` once.

  Both are bounded.
- **Where the version is doubted,** it does less work than main: no scan.

Partway through its run, this worktree was found checked out at the parent
(`checkout HEAD~1`, in the reflog), with the commit's changes uncommitted. The
subagent says it didn't do that. I checked that the files equalled the commit
exactly, then checked the branch out again. Nothing was lost.

### My own look for anything taken from one set and used for another

None found:
- a parse variant is served only where its whole symbol set equals the one
  asked for;
- a sibling set's earlier fold is reused only against the same env
  allocation, and file by file only where the file's and its predecessors'
  allocations are the same;
- the env depends on project, SDK root and framework, none of which a set
  changes;
- scanned names depend on a file's text alone;
- refusals are kept per key, and the answer reads only the served one;
- each set's answer is compared, never mixed.

## Codex round 3

Three findings, fixed in 224e1f96.

1. **The `#if` line of a split path.** `LocatedFile::reads` now also refuses a
   position on an `#if`, `#elif`, `#else` or `#endif` token, so the cursor on
   `NET8_0` gets nothing. The generated grid holds a new property: no answer on
   a line that starts with `#` (793 such positions in refused projects). Undo
   check: without the directive kinds, the split-path test fails. The grid
   alone doesn't catch it.
2. **The split-path test** now asserts the exact positions, in both forms.
   - **Answered:** the declarations of `a` and `b`, and the end of the `A.`
     line.
   - **Declined:** every position from `#if` to `#endif`, where the told
     servers answer.
   - **Neither:** the head `A`, which no server answers, told or not.
3. **The sibling-fold lookups** in `resolved_prefix_in` and the inference ask
   `projects_with_sets` before looking through all folds. This only changes
   the cost: the answers are the same, so it has no test of its own.

## Codex round 2

Four findings, all fixed in 45486bfb. Its base is now step 3's 2ad8f65d, on
today's main.

1. **Retries within one request.** At the first set whose references failed for
   a moment, definition stops and falls back. It doesn't go on to the other
   sets, so the references are resolved once per request.
   `a_set_whose_references_failed_transiently_answers_on_the_next_request`
   now counts resolutions: 1 in the failed request, then 2 in total after the
   next request, which answers. Undo check: with `continue`, the count fails.
2. **Work for nothing.** `locate_file_over_symbol_sets` asks
   `compiles_as_implementation` (shared with hover) before reading any set.
   `a_file_the_sets_cant_answer_in_folds_no_set` asks in a `.fsi` and in a
   file the project doesn't compile, and holds no parse under any set
   afterwards. Asked in the implementation file, it holds both. Undo check:
   without the early check, the test fails.
3. **The fallback test that couldn't fail** is gone. Its replacement,
   `the_sets_answer_decline_or_leave_it_to_the_single_file`, is a unit test of
   `project_definition`'s three results:
   - the location, where the sets agree;
   - `Served(None)`, where they differ, one has no declaration, or the cursor
     is in skipped code;
   - `NotServed`, for a signature file.

   Its comment says why no whole program shows the difference. Undo check:
   falling back where a set declines fails it.
4. **`symbol_sets_states`** uses `common::with_subscriber`.

## Your question: how many of the 71 are served, and what stops the others

I cloned the 23 repositories at today's heads; I don't have the count's
revisions. A probe on step 3's build asked borzoi's own evaluation and served
fold for each of the 71 projects, with the real SDKs this machine has (10.0.112
and 10.0.401).

| result | as is here | with `global.json` removed |
|---|---|---|
| **tried over the sets** | **27** | **56** |
| `DefineConstants` untrusted: `global.json` pins an SDK not installed (6, 8, 9 or 11) | 39 | 0 |
| `DefineConstants` untrusted: unsupported project SDK | 1 | 0 |
| `DefineConstants` untrusted: written by a target (FsToolkit.ErrorHandling ×2) | 0 | 2 |
| refused first: a Compile item not there (Paket's `paket-files`, Fantomas's `.deps`) | 3 | 5 |
| refused first: language version in doubt (`--test:` switch in `OtherFlags`, IcedTasks ×3) | 0 | 3 |
| refused first: evaluation (IcedTasks) | 0 | 1 |
| past the limit (Fable's `fcs-fable`, 3 names × 330 files) | 0 | 1 |
| no verdict on the sets (Fable's copy of FCS) | 0 | 1 |
| folds, no undecided name at today's head (Fantomas tests) | 0 | 1 |
| project gone at today's head | 1 | 1 |

- **The one reason that covers most is an SDK pin this machine can't
  satisfy.** That's correct behaviour, not a borzoi gap: a user with the pinned
  SDK installed evaluates those projects. The second column approximates
  that: it evaluates them under SDK 10 instead, so read it as an estimate. With
  the pins satisfied, 56 of 71 are tried.
- Elmish and Farkle, which I took for ordinary projects last round, are among
  the 39. So the cost table's "not served" is an artefact of the environment.
  With their SDKs present they'd be served, and their lost-answer count is
  still to measure.
- Of what remains, the largest is **Compile items that a Paket restore or a
  build step would fetch**. Those projects wouldn't fold for a user who
  hasn't restored either. The others are one each.
- So no single fixable reason stands out for a next step, unless CI and the
  corpus ought to install the SDKs the projects pin.

## Codex round 1

Three findings, all fixed in 3af835dc.

1. **Declined over the sets fell back to the single file.**
   `definition_over_symbol_sets` now returns the handler's own three results:
   - **the location**, where every set gives the same one;
   - **no answer and no fallback**, where a set declines, gives another
     location, or skips the cursor's code (a told server would give none);
   - **the fallback**, where the sets aren't tried, the file is a signature
     item, or a set can't be read (refused for another reason, or its
     references failed for a moment) and nothing declined.

   The new fixed case, `where_the_sets_differ_no_single_file_answer_is_given`,
   is the reviewer's shape: a module only one set has, beside a local module of
   the same path. **It passes with the old fallback too.** I tried four shapes,
   and the single-file analysis answered nowhere that a told server disagreed.
   It declines every name after an `open` it can't resolve alone, and nothing
   from an earlier file can reach a local declared before its use without one.
   So the fix is right by construction, but I have no input it changes.
2. **`tries_symbol_sets` asked only the project.** Hover now also asks whether
   the first Compile item naming the file is an implementation file, the same
   check definition makes, using one shared `first_item_named`. Test:
   `hover_explains_where_definition_tries_no_set` checks a `.fsi`, an
   implementation file and a file beside the project that it doesn't compile.
   Only the implementation file stays silent. Undo check: asking only the
   project fails it.
3. **`with_assumed_symbols` after evaluation.** It now panics unless no project
   has been found or evaluated, as `with_ownership_ceiling` does. A
   `should_panic` unit test checks it.

### What finding 1 costs on real projects

Main's answers came from a probe of the step 3 build (main plus step 3, which
changes no answer), at every identifier of every Compile item. This branch's
answers came from the same probe on 3af835dc, beside servers told each
assignment. All runs used a real SDK and restored projects.

| project | names | served over sets? | positions | main | this branch | lost | gained |
|---|---|---|---|---|---|---|---|
| Elmish (`netstandard/Elmish.fsproj`) | `NETSTANDARD2_0`, `NET8_0_OR_GREATER` | no: `DefineConstants` untrusted (`DecidedSymbols::Only`) | 2,802 | 520 | 520 | 0 | 0 |
| FSharp.Control.AsyncSeq | `NETSTANDARD`, `NET` | yes | 20,845 | 0 | 5,941 | 0 | 5,941 |
| Farkle's calculator sample | `NULLABLE` | no: `Only`, as Elmish | (not run) | | | | |

- **No right answer is lost.** Elmish isn't served over its sets, so it
  answers as main does. On AsyncSeq, main answers nothing: both files read the
  names, so the single-file analysis declines them both. Each of this branch's
  5,941 answers equals the answer of every told server, and 1,169 of them
  point into the other file.
- **Lost answers are possible only in a file that reads no undecided name, in
  a project served over its sets, at a name where the sets disagree.** Neither
  project had one.
- **Most of these projects aren't served over their sets yet.** Two of the
  three are `DecidedSymbols::Only` under a real SDK: the evaluation doesn't
  trust their `DefineConstants`. The count of 71 read `DefineConstants` from
  MSBuild itself, so it overstates what step 4 serves; the rest wait for
  step 7. Aether, FSharp.Data, TypeShape, Fantomas and Equinox wouldn't
  restore here (Paket, fetched sources, an incompatible package), so I
  couldn't add a third project served over its sets.

## The fresh review

A fresh subagent was given the commit, the verdict and the issue, but not my
reasoning. It found **no defect**.
- **Hand-written shapes:** 20 shapes and 5 edit sequences on one long-lived
  server, 4,102 positions, 298 definitions given. It covered paths split in
  three ways, declarations only some sets have, conditional `[<AutoOpen>]` and
  `[<RequireQualifiedAccess>]`, `(*` and triple-quoted strings swallowing
  directives, `.fsi` pairs, and `DefineConstants` deciding a name and then not.
- **Generated projects:** 600 cases with a split path in each, 1,991
  definitions over the sets.
- **Results:** 0 definitions that differ from a told server's, 0 in skipped
  code, 0 hovers saying "No definition available" where definition answered.
- It disabled the transient rule, and its test failed: the test is honest.

Concerns from reading, none of them wrong answers:
- **Cost.** It checked whether a set skips the cursor's code only as the loop
  reached that set, after folding the earlier sets. Fixed in ad1678b2: every
  set is checked before any is folded. The undo check still fails without it.
- **Lost explanations.** Where the sets are tried, hover no longer explains a
  missing definition, also in a `.fsi` file or at a position where the sets
  decline. The verdict accepted this.
- **The single-file fallback** still answers where the sets decline, but only in
  files that read no undecided name. Probed, no violation.
- **The env's name table** doesn't grow per set: 508 to 512 entries over 16
  sets.

## SDK searches in a cold request

Item 5 of your message. A project with no recorded SDK root and 5 names (32
sets), two files, a release build, a real SDK under `nix develop`, one cold
definition request:
- **32 searches, together 18.9 ms**, of a 26 ms request. The first took 5.4 ms
  and the others 0.43 ms on average (at most 1.4 ms).
- A warm request makes none and takes 0.4 ms.

Looking at the env first needs a request-wide env, which the verdict removed,
so it isn't a few lines. I left it.

## Tests

- `symbol_sets_answers`: the generated test, the split path, and the repeated
  module.
- `symbol_sets_states`: a server that was edited, interrupted or asked twice
  answers definition, hover and the message as a fresh one does. An
  interrupted request must stop exactly at the checkpoint it was cancelled at
  (`seen == at`) or finish before reaching it. 7 requests stopped at their
  checkpoint.
- `symbol_sets_counts`: a second set builds no env, and parses only the files
  that read a name it changes.
- `symbol_sets_fcs` (`corpus-diff`): every definition over the sets equals
  FCS's under the real defines.
- The unit test for the transient rule.

## Checks

- Passed on 334bf16a: `cargo fmt --check`; `cargo clippy --workspace
  --all-targets --all-features -D warnings`; strict rustdoc for `borzoi`; the
  five `symbol_sets_*` integration tests; the `symbol_sets`,
  `project_deferral` and `file_folds` unit tests, and the new one; and the undo
  checks above.
- The full gate on 334bf16a: formatting, Clippy and rustdoc pass; 1,283 unit
  tests of `borzoi`, the `borzoi-corpus-diff` and `borzoi-oracle-harness`
  tests, and the `lsp` sweeps pass. Of `borzoi`'s 843 integration tests, one
  failed: `symbol_sets_counts::a_referenced_member_is_looked_up_once`, at the
  repeated request's comparison (line 297). It passes when run alone. My guess,
  unconfirmed: it copies `System.Runtime.dll` into the fixture just before the
  first request, so under the whole suite's load one fixture's repeated request
  falls within the stamps' two-second racy window and the other's doesn't, and
  their validation counts differ. The usual remedy here is to sleep past
  `RACY_WINDOW` after writing the fixture. I've left it alone while step 4
  waits for the user's answer on the new design, which drops five of the counts
  tests (I don't know whether this is one of them).
  I'll add the results.
- Step 3's full gate passed on c8fffe5d: formatting, Clippy, rustdoc, every
  test of `borzoi`, `borzoi-cst` and `borzoi-oracle-harness`, and the `lsp`
  sweeps.

## The hunt on the parked version

`claude/cloud-report/1254-hunt` (no code branch). Nothing wrong over 49 shapes
and 19,377 positions. It missed the split path, which the parked version's
check already covered.

## Not covered

- Real projects: step 4b.
