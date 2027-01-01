# Answering under every symbol set a build may use (#1254)

A project whose files read an `#if` symbol that the build may add (`NET8_0_OR_GREATER`
when the SDK's targets run, or any name when `OtherFlags` may define one) is refused
today: `FoldRefusal::UndecidedSymbols`. This plan answers for such a project where
every possible symbol set (a *world*) gives the same answer, and refuses where they
don't.

## Why it is sound

Borzoi reads the symbols in one place: the preprocessor, as it parses a file, and it
reads a condition only on a line spelt as an `#if` or `#elif`. Let U be the undecided
names that any such line of the project's files mentions, in skipped regions, strings
and comments too (`borzoi_cst::directives::names_in_conditions`). Whatever symbols are
defined, the names a parse looks up are among U and the decided ones. So the real
build's symbols agree with one world on U, and every file parses the same under both.
So an answer every world gives is the answer borzoi gives under the real symbols.
Nothing rests on the scan being right: a world's fold still refuses a file that reads
an undecided name, as every fold does. It says nothing about whether that answer is F#'s: that is the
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
3. **Find the worlds.** The scan above, and the limit below, worked out with the
   refusal of the project's own fold, from its evaluation and texts alone, before any
   file is parsed under a world. A project holds the folds of one group of worlds at a
   time, and the worlds of one project add at most 32 parses of a file to the caches.
   Each project's own fold keeps its own parse of the file besides, as it does without
   worlds: a file several projects link under different defines has one for each.
   Nothing serves the worlds yet. Held by a
   property test of the scan (every name any parse reads is found), a table of names
   × files at the limit, and a generated test: projects of files with `#if` over random
   names, each with a random real symbol set; the real set agrees with one world on
   every name any world's parse reads, and each file parses the same under both.
4. **Definition over the worlds.** Where the fold refuses for undecided symbols only,
   and the evaluation trusts the project's `LangVersion` (otherwise every world would
   parse some files at every version the build may use), fold each world (lazily, on
   the first request that needs one: the first through the project's ordinary entry,
   which finds the SDK and the env, and every other over the env the first one got,
   with `fold_over`, which can find neither), and answer where every world gives the
   same location. Where a world declines, gives another
   location, or skips the code at the cursor, or the cursor is on a line that holds
   `#if`, `#elif`, `#else` or `#endif` anywhere (wider than any rule of the
   preprocessor's, so a broken directive such as `#if(A)` is covered, and so is
   `let s = "#if"`), there is no answer, and the single-file
   analysis isn't asked: a server told that world's symbols would give none. Where the
   first world can't be read (its project is refused for another reason, or its
   references failed for a moment, as when a restore times out, and the next request
   tries again), the single-file analysis answers, as on a project that isn't
   served. Hover isn't answered over the worlds yet, but in an implementation
   file where they are tried it no longer says there is no definition, which
   go-to-definition may find. The message that explains the
   refusal says that go-to-definition (and, from step 5, find-references) sees other
   files only where every way the build may define the project's `#if` names agrees,
   and hover doesn't yet. Held by the two tests below, two fixed
   shapes (a path split by an `#if`, a module two files declare), and a server that
   was edited, interrupted or asked twice, which answers definition, hover and the
   message as a fresh one does (`symbol_sets_states`).

   4b. **Grade the worlds in the whole-project gate.** Next after step 4, before
   steps 5 and 6: until then CI grades this feature on generated projects only. The
   gate (`corpus-diff`, `tools/ci/project-corpus-gate.sh`) skips a project whose files
   read undecided names (`LoadSkip::DefineConstantsUncertain`). For such a project it
   reads the real build's defines from MSBuild's `FscCommandLineArgs`, with the
   compiler not run (the prototype's `built_defines`), and hands FCS those. The
   handler differential (`compare_handlers`) then holds every definition
   the server gives over the worlds to FCS's, as it holds any project's, and a server
   told the real symbols (`Workspace::with_assumed_symbols`) to the same positions.
   The manifest records each such project and how many of its uses the worlds
   answer, so a change that answers fewer moves it.

   4c. **Hover over the worlds, and the message.** The hover every world gives, the
   same text and range, or none. "Found, but nothing to describe" is a case of its
   own, so a world with no hover doesn't make hover fall back to the single file. The
   message says whether the worlds are tried, and where not, why: past the limit, it
   names the undecided names and the bound.
5. **References, document and workspace symbols, semantic tokens, completion.** By the
   table below. References goes first. The whole project is folded once per world: the
   first through the project's entry, every other over its env. Where every world
   names the same target (the same declaration, or the same handle in the same env),
   and finds the same uses, those are the answer. Where the worlds find different
   uses, the answer is an error (`RequestFailed`) whose `data` holds every use any
   world found: a use a world's own answer leaves out (as the filter for argument
   labels does in `(f) (a = 1)`, worlds or not) is not there either. Where the target
   differs, the cursor is in code a world skips or on a directive's line, or the worlds
   give different reasons for having no list, or some a list and some none, it is an
   error with no uses. Where every world gives the same reason, that reason is the
   answer.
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
| references | the same target and set of locations | the cursor there: an error with no uses. A use there makes the sets differ: an error carrying every world's uses. The intersection would hide a real use |
| completion | the same list | no answer |
| document and workspace symbols | the same list for the file | a declaration some world skips: no list for the file |
| semantic tokens | token by token | no tokens there: less colour, not a false claim |
| diagnostics | the same list for the file | withheld, as now |

The 35 names whose declaration differs by world (each branch declares its own) could
later get every world's location from definition. That's a list of places, which
LSP allows, but no other answer does it today, so it is not in this plan.

## After an edit

Each world's fold is incremental, as today's fold is, so an edit costs about W times
today's incremental fold. The worlds follow the texts: an edit that adds
`#if NET9_0_OR_GREATER` adds a name, so the worlds double, and the next fold of the
project drops the folds of the worlds it no longer tries. An edit that removes the last
mention of a name halves them.

## The limit, and past it

A project is tried where its `#if` and `#elif` lines mention at most 5 undecided names
(32 worlds), and the worlds times its files are at most 1,024, or four times its
files where that is more. Every project the prototype saw has at most 5 names. Of the
71 projects with an undecided name in the count, 1,024 refuses 3: two copies of the
F# compiler in Fable (8 worlds over 330 files, 32 over 424) and Fantomas.FCS (16 over
96). 2,048 would try Fantomas.FCS too, and double the worst case: every file reading
every name, which at 1,024 takes 5 s to 17 s for definition, by file size.
Past the limit, the project is refused as today, and so is one whose undecided names
come to more than 1,024 bytes together (each world's parses hold them for every file),
and one whose `LangVersion` the evaluation doesn't trust: each world would parse a file whose tree may depend on the
version again at each other version the build may use. The limit is decided from the
evaluation and the texts, so no cache, earlier
request or order can change it.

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
  parses it once for every world and refolds each world. However many worlds there
  are, a request obtains its env once, as an ordinary request does, and folds at
  most 32 times: the first world goes through the ordinary entry, and every other
  folds over the env the first one got (`fold_over`), which the request holds until
  it answers.
- **Answers don't depend on what the server kept.** `symbol_sets_evicting`: with
  every fold dropping its env (the name-table cap at 0), each position of generated
  projects answers as it does when envs are kept, members of a referenced package
  among them.

## Not in this plan

- Ruling out worlds that can't happen (`NET7_0_OR_GREATER` without
  `NET5_0_OR_GREATER`). The prototype lost no name to them; it would save time for
  projects with many names.
- `[<Conditional("X")>]` (#2485). Sema gives no type for such a call, so no world's
  answer reads X. Where sema models it, X joins what the worlds vary.
- Names the SDK can't write at all (`TEST_NET6_0_OR_GREATER`). Deciding them outright
  rests on a list of everything that feeds the SDK's names, which isn't closed, and the
  worlds handle such a name for the price of one more name.
