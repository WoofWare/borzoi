# Answering under every symbol set a build may use (#1254)

A project whose files read an `#if` symbol that the build may add (`NET8_0_OR_GREATER`
when the SDK's targets run, or any name when `OtherFlags` may define one) is refused
today: `FoldRefusal::UndecidedSymbols`. This plan answers for such a project where
every possible symbol set (a *world*) gives the same answer, and refuses where they
don't.

## Why it is sound

Borzoi reads the symbols in one place: the preprocessor, as it parses a file. A parse
records every name it looks up (`queried_symbols`). Let U be the undecided names that
some parse reads, closed under "parse every world of U, add what those parses read".
The real build's symbols agree with one world on U, and every file parses the same
under both: the first directive where they differed would read a name outside U that
a parse in that world read. So an answer every world gives is the answer borzoi gives
under the real symbols. It says nothing about whether that answer is F#'s: that is the
question borzoi is held to already, and the tests below hold this to it.

One input is outside it: F# types a call to a member marked
`[<Conditional("X")>]` as `unit` when X is undefined. Sema doesn't model it, so no
answer reads it today. When sema models it, X joins what the worlds vary.

## What the prototype measured

`claude/answers-under-every-symbol-set-1254`, over 32 real projects (the other-authors
report, "The #1254 prototype"): of 131,458 names right with the real symbols, 129,438
(98.5%) were right in every world, and no name was right in every world but wrong with
the real symbols. No project read more than 5 undecided names (32 worlds). Loading a
world cost 0.5 s to 5 s and about 290 MB, 1 GB at most, because the prototype built a
server per world. The losses are honest: a use inside an `#if` (1,847), or a use of a
name that an `#if` declares (173). None came from worlds that can't happen, so this
plan doesn't rule them out.

## Where the worlds live

**In one `SemanticState`, as several folds of the project: one per world.** Not a
server per world. What a fold reads splits in two:

| doesn't depend on the symbols, so one per project | depends on them, so one per world |
|---|---|
| the evaluation, the Compile items, the language version | `project_parses` (its `ParseInputs` holds the symbols) |
| the assembly env (`assembly_envs`, keyed without them) | `resolved_projects`, `prev_resolved`, `inferred_projects` |
| the `Vfs` and the texts | `observed_fold_refusals` |
| the parse memo, keyed by the names each file read (step 2, done) | the diagnostics `resultId` (the set of worlds it covers) |

The env is probably most of the prototype's 290 MB (on my fixtures each world read
every referenced assembly again; the split wasn't measured). Shared this way it costs
nothing per world. A world's parses are the first world's but for the files that read a name the
world changes (about 10% of these projects' files). A world's fold starts from the
first world's fold: `resolve_project_files_incremental` reuses every file before the
first that parsed differently, and every later one whose view hasn't changed.

## The steps

Each merges alone. Steps 1 and 2 change no answer.

1. **Key the folds by project and symbols.** `resolved_projects`, `prev_resolved`,
   `inferred_projects`, `project_parses` and `observed_fold_refusals` are keyed by
   `FoldKey` (the project and a `SymbolSet`), where today each project is served under
   one set, the evaluation's own (`SymbolSet::served`). A `SymbolSet` gives values to
   names the evaluation leaves undecided, and never to one it decides. The suite,
   and `observed_counts`' pins, show nothing moves.
2. **Share a parse between symbol sets that agree on what it read.** Done (#2477): a
   second symbol set parses only the files that read a name it changes, and the suite
   pins that count.
3. **Find the worlds.** A function of the project's parses: the closure above, giving
   the names and their worlds, or "too many" past the limit, or the refusal it meets
   that isn't about symbols. Nothing serves it yet. Held by a generated test: projects
   of files with `#if` over random names, each with a random real symbol set; the real
   set agrees with one world on every name any world's parse read.
4. **Definition and hover over the worlds.** Where the fold refuses for undecided
   symbols only, fold each world (lazily, on the first request that needs one), and
   answer where every world gives the same answer: the same location, the same hover
   text and range. A world that declines, or has no token at the position, disagrees.
   Held by the two tests below. The message that explains the refusal says what the
   worlds came to: that definition and hover still answer, or which names too many
   files read, or that there are too many names.

   4b. **Grade the worlds in the whole-project gate.** Next after step 4, before
   steps 5 and 6: until then CI grades this feature on generated projects only. The
   gate (`corpus-diff`, `tools/ci/project-corpus-gate.sh`) skips a project whose files
   read undecided names (`LoadSkip::DefineConstantsUncertain`). For such a project it
   reads the real build's defines from MSBuild's `FscCommandLineArgs`, with the
   compiler not run (the prototype's `built_defines`), and hands FCS those. The
   handler differential (`compare_handlers`) then holds every definition and hover
   the server gives over the worlds to FCS's, as it holds any project's, and a server
   told the real symbols (`Workspace::with_assumed_symbols`) to the same positions.
   The manifest records each such project and how many of its uses the worlds
   answer, so a change that answers fewer moves it.
5. **References, document and workspace symbols, semantic tokens, completion.** By the
   table below.
6. **Diagnostics.** A file's list is published where every world gives the same list,
   and withheld otherwise, as now.
7. **Projects whose `DefineConstants` is unknown** (`DecidedSymbols::Only`): every name
   an `#if` reads may vary, `DEBUG` too. The same machinery, with more worlds.

## What each request does

An answer is given only where every world gives it.

| request | agree means | at a position in a region some world skips |
|---|---|---|
| definition | the same file and range | no answer |
| hover | the same text and range | no answer |
| references | the same set of locations | a use in only some worlds makes the sets differ: no answer. The intersection would hide a real use |
| completion | the same list | no answer |
| document and workspace symbols | the same list for the file | a declaration some world skips: no list for the file |
| semantic tokens | token by token | no tokens there: less colour, not a false claim |
| diagnostics | the same list for the file | withheld, as now |

The 35 names whose declaration differs by world (each branch declares its own) could
later get every world's location from definition. That's a list of places, which
LSP allows, but no other answer does it today, so it is not in this plan.

## After an edit

Each world's fold is incremental, as today's fold is, so an edit costs about W times
today's incremental fold. The worlds are found again only when a changed file's
`queried_symbols` changes: an edit that adds `#if NET9_0_OR_GREATER` adds a name, so
the worlds double, and the new ones start from the old ones' folds. An edit that
removes the last read of a name halves them.

## The limit, and past it

32 worlds (5 names): every project the prototype saw fits. A count alone doesn't bound
the cost, though: a world parses and resolves again every file that reads a name it
changes, so 32 worlds of a project whose 200 files all read 5 names took 108 s and
780 MB, 32 times its own fold. So the worlds may also take at most four parses per
file and 32 more (`symbol_sets::SPARE_PARSES`), which bounds the first request at
about four times the project's own fold; one file reading 5 names in 200 takes 231
parses and 1.4 s more than its own fold. Past either limit, the project is refused
as today, and the message names the undecided names, as `UndecidedSymbols` does now.
`symbol_sets_counts` pins what a request over worlds costs in parses, folds and envs
built.

## How the tests hold it

- **Against F# under the real build's symbols.** `symbol_sets_fcs` (in `corpus-diff`)
  generates projects with a real symbol set, hands FCS those defines, and holds every
  definition given over worlds to FCS's. On real projects, step 4b.
- **The worlds' answer is the real symbols' answer.** For generated projects in the
  suite (`symbol_sets_answers`), and later for every project the gate serves over
  worlds, a server told the real symbols (`Workspace::with_assumed_symbols`) answers
  every position the worlds answer, the same way. The prototype's count of "right in every
  world, wrong with the real symbols" is this, and it must stay 0. It needs no FCS, so
  the generated version runs in the ordinary suite.
- **The cost.** `symbol_sets_counts`: a second world builds no env and parses only the
  files that read a name it changes; an edit to a file that reads no undecided name
  parses it once for every world and refolds each world.

## Not in this plan

- Ruling out worlds that can't happen (`NET7_0_OR_GREATER` without
  `NET5_0_OR_GREATER`). The prototype lost no name to them; it would save time for
  projects with many names.
- `[<Conditional("X")>]` (#2485). Sema gives no type for such a call, so no world's
  answer reads X. Where sema models it, X joins what the worlds vary.
- Names the SDK can't write at all (`TEST_NET6_0_OR_GREATER`). Deciding them outright
  rests on a list of everything that feeds the SDK's names, which isn't closed, and the
  worlds handle such a name for the price of one more name.
