# #2201: a unit of measure that a library defines through another

Branch `claude/derived-units-2201`, commit `80c477af0`, one commit on `origin/main` `870379e66`. This replaces `ef6d49a74`.

**Where it stands (1 January, paused until the quota resets):** the branch is still `80c477af0`, which this report describes. None of the six findings of Codex's round 1 is started. It goes on top of `1945`. The plan is the rule from the review: answer a derived unit only if it's the one thing that the name can mean in all references, if possible with `claude/names-in-reach-1981`.

## In short

- The reader now lists units like `[<Measure>] type T = tesla`. That includes 46 in FSharp.Core: all the symbols (`m`, `kg`, `N`) and 20 of the names. `float<T>` and `x : T` name the unit, or we give no answer.
- F# finds such a unit only as the last name of a path to a type or a unit. So the resolver leaves it out of every other lookup by name, and every other answer is as it would be without the unit.
- **The issue's own example is still wrong as it's written.** It has `open FSharp.Data.UnitSystems.SI.UnitSymbols`. With the BCL referenced, borzoi ignores an `open FSharp.…` without `Microsoft.`: that is #2212. Spelled `open Microsoft.FSharp.Data…`, the example is right, and so is any other library's unit.

## What it doesn't cover

- After an `open` of a module that holds the unit, the unit's own name gets no answer in a type position. We answer for no type that an opened module brings.
- Two references that both have the name: no answer in a type position, as their order decides.
- #2097 (a unit defined on its own takes its name from an earlier case or value) is as it was.
- Three bugs that `main` has for classes now also happen with these units, where `main` gave the right answer (1 and 2) or none (3), because it didn't know the unit:
  1. `x : T`, where one reference opens a namespace with the unit `T` by `[<assembly: AutoOpen>]` and a later one has a class `T` outside any namespace. F# takes the class.
  2. `x : X.Y.In`, where one reference has a namespace `X.Y` with the unit and a later one a module `X.Y` with a class `In`. F# takes the class.
  3. `open X.Y; open type T; Lf`, with a module `X.Y` in one reference and a namespace `X.Y` that holds only units in another.
- Likewise a project's own `exception T` declared after an `open` of the unit: F# reads `x : T` as the exception, we as the unit. For a library's class, `main` has this too.

## Merging

This and #1945 change the same places, so whichever goes second has conflicts; #1945's report lists them and says what to delete. With #2207 there are small conflicts in `model.rs`, `exprs.rs`, the tests' `common/mod.rs` and `.gitignore`.

## How I know

- **New test, `derived_unit_grid`** (about 45 s): 3,955 answers right over 1,254 files, none wrong; and a second test for a path through a module beside the unit. It crosses how the unit is defined, where it's declared, what else has the name, the order of the `open`s, and 19 uses. Every answer of ours is F#'s. In expressions, patterns, `T.In` and unrelated names, what we say is also exactly what we say with a unit that isn't public in its place.
- **Without the change** an earlier, smaller version of the grid had 401 failures.
- **Each part undone on its own:**

| What I undid | What failed |
|---|---|
| The reader lists no such unit | 527 failures in the grid |
| Units are indexed like other types | 267 |
| Folding an opened module adds units | 468 |
| An `[<AutoOpen>]` module hides a name through a unit | 54 |
| A constructor lookup finds units | 75 |
| An opened module with a unit hides everything | 366 |
| An opened module's unit hides nothing | 150 |
| An `[<AutoOpen>]` module's unit hides nothing | 150 |
| Type arguments don't rule a unit out | 156 |
| A unit can be in the middle of a path | 77 |
| A unit used with type arguments counts as nothing | 91 |
| A nested lookup finds units | the second test (`Outer.T.In`) |

The last two passed at first. I tightened the tests for them, and ran those two again.

- **Reader:** over 84 F# DLLs of about 35 packages, these 46 were the only names that F# can see and we lacked, once #1945's types are read too. (That test comes with #1945.)
- **#2542's test:** `assembly_entities_diff` compares two attributes of each declaration with F#'s, and lists in a manifest what the reader lacks. F# calls a derived unit an abbreviation, and the test didn't know our kind for it, so it went on listing them as missing. Now it knows, and exactly these 46 lines left `assembly_open_attributes.txt`.
- **Other manifests:** only doc-comment keys moved, in `doc_id_fsharp`: 46 `miss` lines in each of nine FSharp.Core versions became hits, and `metre` in our own fixture. Two hand-run manifests there, for FsCheck and Fantomas.FCS, don't match `main` either; I left them.

## What the subagent tried and found

One fresh subagent, three rounds, about 9,000 programs of its own.

1. My first version gave a wrong answer (`T.StExt`, an extension on an older `T`) and lost right ones. I'd listed the units like other types and patched the lookups.
2. The second gave two (`T.In`, `T.Un.Ca` with a module `T` beside the unit). I turned the rule round: hidden unless asked for.
3. The third had no wrong answers of its own, but opening a module that holds only such units silenced the whole file. Now it silences only the units' names.

I then replayed all of its programs, about 100,000 graded uses, on the final version and on `main`: about 3,400 wrong answers became right, and the only new wrong ones are the bugs listed above.

## Checks

I rebased this after I'd first handed it over, because `main`'s #2542 conflicted with it. In `fsharp_pickle_merge.rs` both change one struct, and I kept both sides. #2542's new test also needed a change (see "How I know").

| Check | Where | Result |
|---|---|---|
| `cargo fmt --check`, clippy on the workspace, featureless clippy (assembly, sema), strict rustdoc | the final commit | pass |
| The reader's tests (`assembly_entities_diff`, `signature_attribute_grid`) | the final commit | pass |
| Assembly tests | before that last change to one test | 595 + 503 pass |
| Sema tests | before that last change to one test | 377 + 1,951 pass |
| LSP tests | `6688e481` | 1,274 + 829 pass |
| `project-corpus-gate.sh` | `ee4d0671a` | all 8 steps pass, no manifest moved |

The LSP tests, the project check and the sweeps are left to CI on this base. `main` has since gained #2552 and #2556, two parser changes; the branch merges with them cleanly.

Also:

- `corpus-sweeps.sh sema lsp`: all 13 steps pass, but not all on one base. `infer-extension-damage` ran on `39f83771`, the eight that aren't named above on `9c524b02`.
- The test suites ran in the `gate` profile (optimised, with debug assertions), not the default one.
- On an earlier commit, one sema test failed and one sweep was killed. Both were the machine's fault: another of my runs was writing `fcs-dump`'s output, and memory ran out. Each passed alone. Later a project check stopped on a full disk, and passed once I'd made room.
- The breakages and the replay of the subagent's programs ran on earlier versions of the same code, and weren't run again.

## Not checked

`InternalsVisibleTo` with an internal unit, and what hover and completion show for these units.

## Worth an issue

- The three bugs above, and the project's exception.
- `T.Lf` with a type `T` that has no `Lf` and an older union case, or an extension on an older type `T`: F# goes on to the older one, and we name the type. Found with records, interfaces and units defined on their own; `main` has it.
- `open N1` (class `T`), `open N2` (`module T`), or the other way round, then `T.Lf`: F# reads a module before any type.

