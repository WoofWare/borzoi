# #1254 step 4: definition and hover over every symbol set

Branch: `claude/definition-over-symbol-sets-1254`, one commit (bcba4597) on
step 3 (`claude/find-the-symbol-sets-1254`, b9e1aa0a), which is on step 1.

## What it does

Sometimes a project is refused only because its files read `#if` names that
its build may add. In that case, go-to-definition and hover now find the
symbol sets (step 3). They fold the project under each set, starting lazily
from the first request that needs one. They answer only where every set
gives the same answer: the same location for definition, and the same text
and range for hover. If a set declines, has nothing at the cursor, or reads
the file as a signature, it disagrees, and the request falls back exactly as
it does today for a refused project.

`LocatedFile` now carries the set it was located under, and
`SemanticState::locate_file_over_symbol_sets` locates the file under every
set. A set's fold starts from another set's earlier fold against the same
env. Sema's incremental fold then resolves again only what that set
changes. Inference is reused only where `shared_prefix` allows it.

## What the user is told

The editor message that explains why the project is refused now also says
what the symbol sets came to. A request records this on the refusal
(`SymbolSetsVerdict`), and a later refusal under the same evaluation keeps
it. There are three versions:

- "…`#if` directives read NET8_0, which the build may define or not, because
  …; go-to-definition and hover still answer where all 4 ways the build may
  define them agree"
- "…; the project's files read NET8_0, TRACE, which only the build decides,
  in too many places for go-to-definition and hover to try every way it may
  define them: they stopped after 45 parses, 7 name resolutions and 0 type
  inferences of its files"
- "…; the project's files read 6 such names (A, B, C, D, E, F), more than the
  5 for which go-to-definition and hover try every way the build may define
  them"

Where the sets answer, the sentence about what is lost no longer says that
definition and hover won't see other files. It says that they answer only
where every way the build may define the names agrees, and that
find-references, completion, document and workspace symbols, semantic
tokens and diagnostics fall back to single-file analysis.

`the_message_says_what_the_symbol_sets_came_to` holds the wording.
`symbol_sets_counts` holds that a request records the verdict, both where the
sets answer and where they are too dear. Undo check: without the recording,
both of those tests fail.

## Tests

- **Against a server told the real symbols** (`symbol_sets_answers`, in the
  ordinary suite): 32 generated projects. Their bindings sit under `#if`
  over names the project defines and names the build may add. Uses cross
  files, and each case has a random real set. At every identifier, every
  definition and hover the plain server gives must equal the answer of a
  server built with `Workspace::with_assumed_symbols(real)`. Over the run,
  31 projects were refused under their own symbols. The plain server gave
  108 answers over the sets, every one equal to the reference, and declined
  at 395 positions. Undo check: answering where the sets disagree fails it.
- **Against FCS under the real symbols** (`corpus-diff`'s
  `symbol_sets_fcs`): 24 generated projects with nested `#if`. FCS is given
  the project's defines plus the real set. At each use FCS declares in the
  project, every definition the server gives at the use's last character
  must be FCS's declaration, its whole range included. Each file also
  declares values that don't depend on a symbol, and uses the previous
  file's, as most of a real project's names don't depend on one. F#
  declared 254 uses in the project. The server answered 107 of them over
  sets, and 100 of those answers are in another file. The same undo check
  fails it.
- **What it costs** (`symbol_sets_counts`, pinned): 6 files, the first of
  which reads k names, so 2ᵏ sets.
  - The first definition builds 1 env, does 2ᵏ folds, and parses
    n + 2ᵏ − 1 files.
  - Asking again computes nothing.
  - An edit to a file that reads no undecided name parses 1 file and does 2ᵏ
    folds, and builds no env.

## Codex round 1

There were six findings, none a wrong definition or type:

1. **Hover said "No definition available" where definition worked.** Hover
   now tells the three cases apart.
   - The sets agree on the hover: it is the answer.
   - Every set has a hover over the same range, they differ, and they agree
     on the definition: the hover is headed "Depends on the build's `#if`
     symbols". It says the name is the same declaration whichever of the
     names (listed) the build defines, but what hover shows of it, such as
     its type, depends on which. Go-to-definition still finds it.
   - Otherwise there is no answer over sets.

   The answers test holds that a definition is given wherever this hover is.
   `a_hover_the_sets_disagree_on_says_it_depends_on_the_symbols` is the
   case. Undo check: without this hover, both tests fail.
2. **The warning contradicted itself.** Where the sets answer, it now says
   what is still missing (above).
3. **Old sets stayed in memory.** Step 3's search now drops every set it no
   longer finds, with its folds, resolution, inference and parses. Step 4
   reaches the sets only through that search, so one place does both.
4. **The FCS test asked at the wrong place.** For `M0.same`, F#'s use spans
   the whole path, and the test asked at `M0`. It now asks at the last
   character, and asserts how many answers cross files (numbers above).
5. **The answers test's `continue` skipped the definition** where the hover
   was the file's own. Now only that hover is exempt.
6. **The FCS test compared only the start of the range.** It now compares
   the whole range.

`TooDear` now carries the parses step 3 counted, rather than a file count.
So the message names the names and the parses it stopped after.

## Codex round 2

Still no wrong definition or type. Five findings:

1. **Parses didn't bound the work.** Now one budget covers parses, name
   resolutions and type inferences: at most 4n + 32 of each for n files,
   counted as they happen. The request owns it (`Effort`) and hands it to
   step 3's search and to every set's fold. Before each set, a request
   past it stops, answers as for a refused project, and records what it
   had done for the message.

   `folds_too_dear_stop_the_request` holds this: 41 files, the first of
   which exports a binding of its own under each of 5 names. Each set parses
   only that file again, but resolves every file after it again. The request
   stops with 196 < resolutions ≤ 237 and fewer than 32 folds. Undo check:
   without the check before each set, it answers after folding all 32.
2. **The env was asked for again for every set.** The first set's fold gets
   the env and puts it in the request's `Effort`, and every other set uses
   that one. So a reference that takes long to resolve, such as a restore, is
   resolved once. If the env is one a transient failure left uncached, the
   request folds no more sets, as a request over one fold answers nothing
   past such an env either. I couldn't write a test for a failing restore
   here (it needs a real `dotnet restore` that fails), so this rests on the
   code.
3. **Hover said "unavailable" where definition worked.** Hover now decides
   from the definition first (above). If the sets agree on the definition,
   hover answers where every set's hover is the same. Otherwise, including
   where a set has none, it says what it shows depends on the build's
   symbols. It never says "No definition available" there. The answers test
   holds this at every position of a refused project where definition
   answers.
4. **Parses left behind by a refused search:** settled by step 3's caches
   bounded by size.
5. **The test let any "depends" hover pass.** It now accepts one only where
   servers told each of the 8 ways of giving the 3 undecided names values
   give different hovers there. And it counts declines before filtering
   anything (388 now).

## What 2, 4 and 32 sets cost

These are the first definition in the last of 200 files, each with 20
small functions. Debug build, one process per row, and the resident-memory
growth includes the state the server keeps.

**One file reads the names:**

| sets | time | resident growth | folds | parsed | parses reused | envs |
|---|---|---|---|---|---|---|
| 1 (told the symbols) | 3.2 s | 36 MB | 1 | 200 | 0 | 1 |
| 2 | 3.3 s | 37 MB | 2 | 201 | 202 | 1 |
| 4 | 3.3 s | 38 MB | 4 | 203 | 600 | 1 |
| 32 | 4.6 s | 47 MB | 32 | 231 | 6,172 | 1 |

**Every file reads the names**, which is the worst case:

| sets | time | resident growth | folds | parsed |
|---|---|---|---|---|
| 1 | 3.3 s | 36 MB | 1 | 200 |
| 2 | 7.2 s | 60 MB | 2 | 400 |
| 4 | 13.3 s | 106 MB | 4 | 800 |
| 32 | 108 s | 779 MB | 32 | 6,400 |

So each set costs about one cold fold of every file that reads a name it
changes, and of every file after it whose view changed. Counting sets
doesn't bound the cost, so 32 sets were too dear in the worst case. I didn't
lower the limit on names (5). Instead step 3 refuses with `TooDear` when the
sets would take more than 4n + 32 parses for n files. That bounds the first
request at about four times the project's own fold. With the bound in place:

| case | result | time |
|---|---|---|
| every file reads 5 names | declined | 1.3 s |
| every file reads 3 names | declined | 1.4 s |
| every file reads 2 names | answered | 13 s |
| one file reads 5 names | answered | 4.6 s |

## The adversarial subagent

A fresh subagent got the code and the issue, but not my reasoning. It
compared the plain server with a server told the symbols at every character,
for every real assignment, over about 380 generated projects. These covered
`module rec`, a module header under `#if`, union cases, records, members,
`[<AutoOpen>]`, `open` under `#if`, active patterns, `.fsi` pairing under
`#if`, edits to files and to `DefineConstants` between requests, and two
projects in one state. It found no wrong answer and no stale one.

It did find one case where the test's claim was false. Where the sets
disagree, hover in a file that reads no `#if` falls back to that file's
single-file hover. That is today's behaviour for any refused project, and it
can leave out a type that the reference shows (`a` — value against
`a : int`). I kept the fallback. Dropping it would take that hover away from
today's users, and it says nothing wrong. The test now accepts that hover in
such a file, and its reproduction is a fixed case
(`a_hover_the_sets_disagree_on_is_the_files_alone`).

## `[<Conditional>]` (#2485)

Sema gives no type for such a call. The subagent checked this: hover on
`let r = K.Log 1`, with `Log` marked `[<Conditional("TRACE")>]`, shows no
type with or without TRACE. So no answer over sets depends on it.

## Not done

- **The whole-project gate still skips a project with undecided names**
  (`LoadSkip::DefineConstantsUncertain`), so CI doesn't yet grade this on any
  real project. The plan now has a step 4b, next after this one's reviews and
  before steps 5 and 6. It reads the real build's defines from MSBuild's
  `FscCommandLineArgs` (the prototype's `built_defines`), gives them to FCS,
  and puts such projects through the handler differential and the
  told-the-symbols check. Until then, FCS holds step 4 only through the
  generated fixtures above.
- Folds under non-served sets can owe extra semantic-token refreshes (from
  step 3's subagent). They only cost requests.
- The subagent didn't probe: definitions into a referenced assembly or a PDB
  fetch, `#line`, files linked from two projects, or a request superseded
  partway through.

## Checks

- On bcba4597: `symbol_sets_answers` (108 answers over sets, 388 declined,
  1 depends hover), `symbol_sets_counts` (3 tests), `symbol_sets_fcs` (254
  uses, 107 answered, 100 across files), and the unit tests of
  `project_deferral`, `symbol_sets`, `file_folds` and `parses` (66) pass. The
  undo checks above fail as they should.
- Waiting: the full gate (formatting, Clippy, rustdoc, `cargo test -p borzoi`
  and `-p borzoi-corpus-diff`, the `lsp` sweeps) runs after the subagent you
  suggested. It's asking which request can be made slow, or contradict
  another. I'll say here what it finds.
- Before round 1 (2db02a94), the full gate passed, and no sweep manifest
  moved.
- The two new generators have rows in `boundaries.tsv`.
- Left to CI: `tools/ci/project-corpus-gate.sh`.
