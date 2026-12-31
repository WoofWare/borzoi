# #1254: answer only where every possible symbol set agrees (first report: points 1, 2, 3 and the prototype)

The prototype is on `claude/answers-under-every-symbol-set-1254`, at `6837349` on `origin/main` `9dddaa8`. It's for measuring, not for merging: four commits, which I'll squash before any review.

## The short answer

- **The argument holds, for the claim we need:** an answer that every world gives is the answer we'd give if we were told the real symbols. Our server reads the symbols only when it parses, and the closure over what the parses read covers the real build's world.
- **It doesn't make our answers F#'s where they weren't already.** The subagent found that F# reads the symbols outside `#if` too, through `[<Conditional("X")>]`, which changes a call's type to `unit` when X is undefined. Sema doesn't model that. It's a latent gap today, for every project; worth an issue.
- **The cost is small for real projects:** 71 of 807 open-source projects read a name we can't decide, with at most 5 names (32 worlds), and 56 of them need at most 4 worlds.
- **The prototype runs, and found nothing wrong on its fixtures.** Every answer that all worlds agree on is the real world's. The losses are where answers really differ by framework, or where the worlds include impossible ones (both `NET8_0_OR_GREATER` and `NETSTANDARD2_0` off).

## Point 1: is the argument sound?

**Yes, with one correction: what the worlds prove is that our answer equals our answer under the real symbols. Whether that answer is F#'s is the question it always was.**

The argument:
1. `DecidedSymbols` already says, for every name it calls decided, whether the real build defines it. For each other name, the real build either defines it or doesn't. So the real build's symbols are one of the worlds, as far as names that we read go.
2. **Our server reads the symbols in one place only: the preprocessor, when it parses a file.** Sema is never handed them, and nothing we read from MSBuild depends on them: the Compile items, references, language version, `OtherFlags` and `NoWarn` are evaluated before the targets that add symbols run. (A target outside the SDK that changes `DefineConstants` makes the evaluator say "any name"; that still enumerates fine, below.)
3. So only undecided names that some `#if` reads matter. We find them by closure: parse every file with the names we know of set to false, add any undecided name that a refused file reads, parse each new world, and repeat until every world parses. A parse records exactly the names it looked up (`queried_symbols`).
4. Take the world w that agrees with the real build on those names. If some file parsed differently in w and in the real build, the first directive where they differ would read a name whose value differs. That name is neither decided nor in our set, yet w's parse read it, and the closure would have added it. So every file parses the same, and every answer is the same.
5. Hence an answer that every world gives is the answer we'd give under the real symbols.

**What the subagent found that breaks the stronger claim (reproduced with fsc):** F# reads the symbols outside the preprocessor too, through `[<System.Diagnostics.Conditional("X")>]`. When X is undefined, a call to such a member is typed as `unit`: `let f () = C.M()` is `unit -> unit` without TRACE and `unit -> 'a` with it, with no `#if` anywhere, and the same holds when M is in a referenced DLL. So "the defines affect only `#if`" is false for F#. It doesn't touch point 5, because our sema doesn't read the symbols. It means our answer can differ from F#'s in every project today, worlds or not. Sema doesn't model `Conditional` at all. No wrong answer comes out of it yet, because sema declines those calls' types (the subagent checked hover on a restored project). That's an issue to file: model `Conditional` (the attribute's argument can be a `[<Literal>]`), and make its names part of what a project's symbols decide.

**The rest, checked by the subagent:**
- fsc defines nothing but `COMPILED` by itself (reproduced).
- `#if` inside comments and strings is ignored by both (reproduced).
- Odd names (`A'`, `É`, `true`) are read alike (reproduced in fsc, and borzoi's tests cover them).
- `DefineConstants` with a wildcard isn't expanded (reproduced).
- F# project references are read as built DLLs, so worlds don't multiply across projects (read in code).

**Where the set of worlds is unknown:**
- **`DecidedSymbols::Only`, defines unknown:** `DefineConstants` itself is in doubt, so even `DEBUG` might be on or off. Worlds still work if every name an `#if` reads may be either way. The prototype doesn't cover this yet: `with_assumed_symbols` fills in only `AllButAdded`.
- **`AnyNameAdded` (a target outside the SDK, or `OtherFlags` that may define):** the closure handles it, because only read names matter. But such a target can also remove a name, which `AllButAdded` doesn't allow for. That's #2428's claim, not this one, and this inherits it.
- **Files we never parse:** a Compile item that a target adds holds `#if`s we can't see. That gap exists today too.
- **The real build means the Debug build we evaluate.** For a Release build, `DEBUG` is decided, so no world varies it.

## Point 2: what "agree" means

**The rule: an answer is given only if every world gives the same one, and a world that declines disagrees.** Positions are byte offsets in the same text, so answers compare directly.

| request | agree means | where a position is in a region some world skips |
|---|---|---|
| definition | the same file and range | that world has no token there, so no answer |
| hover | the same text and range | no answer |
| references | the same list (as a set) | if a use exists in only some worlds, the lists differ: no answer. Giving the intersection would hide a real use, which is a wrong answer for a list we claim is complete |
| completion | the same list | no answer |
| document and workspace symbols | the same list for that file | a declaration in a region some world skips makes the lists differ: no answer for the file's list, unless we accept a list that drops it (not complete) |
| semantic tokens | token by token: keep the tokens every world gives | a skipped region is "inactive" in some worlds and code in others: no tokens there. Fewer tokens is less colour, not a false claim |
| diagnostics | the same list for the file | differ: withhold the file's list, as today |

The honest answer inside a region that some world skips is none. The real build either compiles it or not, and we can't tell which.

Two costs, not soundness problems (from the subagent):
- **Many worlds can't happen.** For example, `NET8_0_OR_GREATER` off with `NET9_0_OR_GREATER` on. Code that only checks in the real world may fail to resolve in the others, so those answers disagree and we give none. That's exactly the `#if NETSTANDARD2_0 … #else` code that uses newer APIs. Ruling out impossible worlds is a later step: it needs the framework ladder, which is what #2285 modelled.
- **Caches must key on the world**, such as the parse cache and the diagnostics `resultId`.

## Point 3: the cost

**The numbers (the other-authors session ran the count script over its restored corpus):** 807 projects in 43 open-source repositories, 980 project-and-framework pairs (33 more didn't evaluate). Taking the most names over a project's frameworks:

| undecided names a project reads | projects | worlds |
|---|---|---|
| 0 | 736 | 1 (no change) |
| 1 | 40 | 2 |
| 2 | 16 | 4 |
| 3 | 8 | 8 |
| 4 | 5 | 16 |
| 5 | 2 | 32 |

- **71 projects read a name we can't decide, and none needs more than 32 worlds.** 56 of them need at most four.
- **No project's `OtherFlags` may define a symbol**, so the "any name" case didn't occur.
- The names, by how many project-framework pairs read them:
  - `NET11_0_OR_GREATER` 33, `NETSTANDARD2_0` 22, `NET9_0_OR_GREATER` 20, `NET6_0_OR_GREATER` 18, `NET10_0_OR_GREATER` 15, `NET5_0_OR_GREATER` 14;
  - `NULLABLE` 12, `NET8_0_OR_GREATER` 11, `NET` 11, `NETCOREAPP` 10;
  - and a tail.
  - One is `TEST_NET6_0_OR_GREATER`, a project's own name that our rule (`*_OR_GREATER`) counts as one the SDK may add. That costs answers, not soundness.
- **Few files change between worlds.** The 71 projects have 2,222 files, and at most 228 of them read an undecided name. (The script counts `#if` lines in skipped regions too, so that's an upper bound.)

**The cost model.** A world costs a parse of every file and a fold of the project.
- **The prototype loads each world from scratch**, so its time and memory are about W times today's for that project. That's the upper bound, and what the `worlds` command measures (`load_seconds` per world, resident memory before and after).
- **Two kinds of sharing would bring it close to one load.** Measured on fixtures so far; the corpus run is next.
  - **Parses:** a file whose `#if`s read no undecided name parses the same in every world. A parse cache keyed by the text and the values of the names that the file actually read (not the whole symbol set) would share it, so about 90% of these projects' files would parse once.
  - **Resolution:** a world is an edit of another world, made only in the files that read an undecided name. `resolve_project_files_incremental` already reuses every file before the first changed one, and every later file whose view of the earlier ones hasn't changed. So a world costs about the files from its first `#if` onwards.
- **After an edit:** a world-aware server re-folds each world, each incrementally, so an edit costs about W times today's incremental fold. With W ≤ 4 for most of these projects, that's acceptable. With 32 it may not be, which is where tying names together comes in (below).

**Tying names together (asked about if the plain way is too slow):** two names read only inside one expression, such as `#if A || B`, need only the values of the expression, not of each name, so one bit instead of two. That's sound without modelling the SDK: the closure works on what each directive reads, and a directive's outcome is all the parse depends on. Grouping names by the set of directives that read them, and enumerating the distinct outcomes of those directives, gives the same answers with fewer worlds. I haven't built it, because the counts say the plain way stays at 32 worlds or fewer.

## The prototype

- **`Workspace::with_assumed_symbols`** gives an undecided name a value. It never changes a name the evaluation decides, so it can only fill in what we don't know. A `ruled_out` set in `DecidedSymbols::AllButAdded` makes "assumed undefined" a decided value.
- **`borzoi_corpus_diff::worlds`** finds the names by the closure (it parses each world, adds the names a refusal reports, and repeats), loads every world, and grades each against FCS under the real build's symbols. A use counts as answered only if every world gives FCS's answer. A world that declines, or doesn't record the use, counts as disagreeing; a world that records it twice keeps the worse grade.
- **It also checks the argument as it goes.** `combined_right_real_not` counts uses that every world answers rightly but the real world doesn't, and the argument says it's always 0. The real world is always one of the enumerated worlds.

**One command, for point 4** (on a folder of restored projects, from the repository root):

```sh
BORZOI_PROJECT_CORPUS=/path/to/projects BORZOI_PROJECT_EXHAUSTIVE=1 \
  nix develop -c cargo run --release -p borzoi-corpus-diff --bin worlds > worlds.jsonl
```

- It writes one JSON line per project, and a summary to standard error.
- `BORZOI_WORLDS_LIMIT` caps the worlds (16 by default; set 32 for these projects).
- **The real symbols** come from MSBuild: the build's own targets up to the compiler step, with the compiler not run, read from `FscCommandLineArgs`, for the target framework we serve. That writes what a build writes under `obj/` before it compiles. To pass them instead, set `BORZOI_WORLDS_DEFINES` to a JSON file that maps each project's absolute path to its list.
- **Projects with no undecided name** are reported as `NoUnknownNames` and cost one evaluation.

**On two fixtures** (debug build, SDK 10): two frameworks, `#if NETSTANDARD2_0 … #else`, and `#if NET8_0_OR_GREATER` around an `open`, a member, a whole module, a parameter list, and a nested `#if`.

| project | names | worlds | real world (right/wrong/none) | every world agrees (right/wrong/none) | agreed but real not | load per world |
|---|---|---|---|---|---|---|
| Multi | `NET8_0_OR_GREATER`, `NETSTANDARD2_0` | 4 | 19/0/28 | 5/0/42 | 0 | about 2.2 s |
| Single | `NET8_0_OR_GREATER`, `NETCOREAPP` | 4 | 6/0/6 | 4/0/8 | 0 | about 1.9 s |

Every lost answer is one of two kinds (the command lists them):
- a use inside a region that some world skips;
- a name whose definition differs between worlds (`describe`, defined differently under `NETSTANDARD2_0`; the parameter `a` of the two parameter lists).

Two of the four worlds can't happen for these frameworks. Pruning them would win most of these back, but needs the framework ladder (#2285's model).

**Memory:** about 190 MB more per world in a debug build, mostly because each world loads its own copy of the referenced assemblies, which don't depend on the symbols. Sharing them is the first thing a real implementation needs.

## Point 5: smaller first steps

- **Single-file answers for a file whose regions declare nothing that other files see.** The cross-file answers are then the same in every world, and only the file's own answers need comparing. This is the cheapest and safest first step, but it saves few of these projects: most of their `#if`s wrap declarations.
- **Sharing parses and the assembly environment across worlds** (point 3). That's the cost, and it's independent of how worlds are exposed.

## Not done yet

- **Point 4 on the corpus:** the command above, run by the other-authors session.
- **Requests other than name resolution:** the prototype grades the resolution comparison only, not hover, references or the handlers. The handler comparison can be made world-aware the same way, with one server per world.
- **Projects whose defines are unknown** (`DecidedSymbols::Only`): not covered by the hook yet.
- **No tests in the suite yet.** The checks are the fixture runs above. Clippy is clean on `borzoi` and `borzoi-corpus-diff`.

## Worth an issue

- **`[<Conditional("X")>]`:** F# types a call to such a member as `unit` when X is undefined (reproduced; with no `#if`). Sema doesn't model it.
- **`TEST_NET6_0_OR_GREATER`:** a project's own symbol, which our `*_OR_GREATER` rule counts as one the SDK may add.
