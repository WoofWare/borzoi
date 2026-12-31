# #2171: functions that share a compiled name

Branch `claude/shared-compiled-names-2171`, one commit on `9dddaa8`, which merges
cleanly with `main` at `7ffdad0`: `3bfc3b14737f6663910aaf8e2b55f6da307d8266`.

## What it claims

Functions of a library's module that share a `[<CompiledName>]` each have their
own F# name, type, documentation and source position. Active patterns too. Both
programs in the issue now go to the library.

The compiler writes the F# name on each method that it renames, in a
`[CompilationSourceName]` (`GenMethodForBinding` in `IlxGen.fs`). The reader
matches the names in the F# signature to methods by it. It used to throw the
attribute away and give up where the names of a group differed.

Two rules keep that certain:

- **Only a written attribute counts.** An extension member `Foo` of `String` and
  ``let ``String.Foo`` `` both compile to a plain `String.Foo`, and nothing says
  which is which.
- **F# code can write the attribute by hand.** The compiler's own comes last, so
  the last one is the name. If more methods claim a name than the signature has
  functions of it, no method gets it.

Where a name's method is in doubt, the module records that it couldn't read the
name, so nothing older answers it.

## What it doesn't claim

- Those doubtful names get no answer. No real package that I checked has one.
- Renamed properties and literals: #2197, on its own branch.

## How I know

`shared_compiled_names_diff` builds a library with the real compiler. Functions
in it share a name and differ by parameters, by result alone, by grouping and by
type parameters. It also has active patterns, private and signature-hidden
functions, extension members, self-opened modules and attributes written by hand.

- Every public name's type is F#'s. A mix-up of two methods shows, which a
  comparison of names would miss.
- Every name's source position and documentation key.
- 83 uses, by `open` where an older name is in scope, and by dotted path.

In 99 F# libraries from NuGet, 23 compiled names are shared (Expecto, Logary,
FsCheck, ExtCore, FSharpx.Collections and others): 55 F# names have F#'s type,
none is wrong, and 2 can't be compared, since their types have a unit of measure.

Undoing each of the five parts fails the tests.

## What the subagent found

It reviewed the first version and found regressions, all fixed and in the
fixture:

- Three shapes with an extension member gave a function another's method. I had
  read a missing or doubled attribute as evidence.
- A renamed method of a class with a second, hand-written attribute lost its
  name, and an inherited method answered.
- The fixture's hidden functions weren't in the DLL, because the compiler drops
  one that nothing calls. They are kept now.
- Nothing tested documentation or positions of shared names. That test is new.

It also mutated three DLLs about 75,000 times without a panic, and compared 210
real DLLs before and after: 39 methods changed, and all only gained facts. That
was the first version. I didn't repeat either on the final one.

## A manifest that moved

One line of `doc_id_fsharp/DocIdsFs.txt`, `RankShared`, from a miss to a hit. A
hidden helper of the same compiled name made its documentation key ambiguous, and
the recorded name settles it. The match is right: `rank2` takes `int[,]`.

## Checks

The commit was amended after these runs, to reword one comment. Only the format
check was repeated.

- `cargo fmt --check`: clean.
- Clippy (workspace, and `assembly` and `sema` without features) and strict
  rustdoc: clean.
- `borzoi-assembly`: 595 library tests pass. Of the other 500, one failed, on the
  manifest line above. I checked the line, regenerated it, and its group passes
  (5).
- `borzoi-sema`: all pass (374 library, 1,934 others, 4 doctests). The first run
  was killed for lack of memory, because I ran too much at once; these figures are
  from a run alone.
- `borzoi`: 1,262 and 823 pass. `borzoi-corpus-diff` (105 and 47) and
  `borzoi-oracle-harness` pass.
- The whole-project gate's first step (`resolution`): passes on this commit, and
  its manifest doesn't move.
- **Left to CI:** the `sema` and `lsp` sweeps and the gate's other steps. None has
  run on this branch.

## Not checked

- The final version wasn't reviewed by a second subagent.
- `cst`, `msbuild`, `nuget` and `print` tests: nothing they use changed.

## For whoever merges

**If `claude/library-active-patterns-108` lands first,** its test
`the_reader_counts_what_each_pattern_takes` expects three rows for functions that
share a compiled name to be unmatched. This change gives them their F# names, so
those rows go. I'll rebase this branch and take them out when that happens.

This branch, `claude/library-active-patterns-108` and
`claude/renamed-members-2197` each add the same `library-members` request to
`tools/fcs-dump/Program.fs` and its reader in `common/mod.rs`, word for word, so
that each stands alone. #2197's branch has the same `type_writer.rs` too. #2171
and #2197 both change `fsharp_pickle_merge.rs`'s `rebuild_module_member_list`
and the same manifest, in different places.
