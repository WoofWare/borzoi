# #1945: types that only a library's F# signature has

Branch `claude/inline-il-types-1945`, commit `f5194bb85`, one commit on `origin/main` `870379e66`. This replaces `310277aae`.

**Where it stands (1 January, paused until the quota resets):** the branch is still `f5194bb85`, which this report describes. None of the five findings of Codex's round 1 is fixed on it. I've drafted 1, 3 and 5 and a test for 2 in my container only, and haven't run any of it. Finding 4 comes with `agrees`. It goes on top of `2207`, whose count finding 2 needs.

## In short

- The reader now lists every type that F# defines by inline IL (`voidptr`, `nativeptr`, `ilsigptr`, `byref`, the array types) and every type with a unit of measure (`float<'m>`, FSharp.UMX's `string<'m>`). `main` had 96 names of FSharp.Core missing without a word: these 50, and 46 units that #2201 lists.
- They're a new kind of entity, `EntityKind::SignatureOnly`. F# finds one only when it looks for a type, never in an expression or a pattern. So the resolver leaves them out of every other lookup by name: after `open FSharp.UMX`, `string 3` is still the function.
- **The experiment's "46 types of Fantomas.FCS are dropped" isn't a loss.** In the five versions that I read, the reader lists every type that another assembly can name. From the experiment's code, I think that it counted types that aren't public. I didn't count them again to be sure.

## Merging with #2201

The two branches change the same places. Whichever goes second has conflicts in `fsharp_pickle_merge.rs`, `assembly_env.rs`, `lookup.rs`, `open_scope.rs`, `types.rs`, the tests' `common/mod.rs`, `assembly_entities_diff.rs` (one comment), `.gitignore`, `assembly_open_attributes.txt` and the FSharp.Core `doc_id_fsharp` manifests. Both treat their entities alike there (hidden unless a type lookup asks), so the two conditions go side by side. The `doc_id_fsharp` manifests need both sets of `hit` lines, and `assembly_open_attributes.txt` needs both sets of lines gone.

`reader_names_diff.rs` also asserts that exactly 46 units of FSharp.Core are missing for #2201. Whoever merges second has to delete `is_issue_2201` and that assertion.

With #2207 there are small conflicts in `assembly_env.rs` (`type_arities_named`), `common/mod.rs` and `.gitignore`.

## What it doesn't cover

- After an `open` of a module that holds such a type, the type's own name gets no answer in a type position. An `[<AutoOpen>]` module is the same. We answer for no type that an opened module brings.
- Two references that both have the name: no answer, as their order decides.
- The type's members and what it stands for. `x : float<m>` names the type, but inference doesn't know its values any better than before.
- `open FSharp.X` without `Microsoft.`, where the BCL is referenced (#2212): borzoi ignores that `open`, so the older type still wins.

## The list of names

`reader_names_diff` is a new test. It compares every type, module, exception and unit that F# sees in a library, and that another assembly can name, with what the reader lists, by name and by kind. A name that's missing has to be reported as missing by the reader itself.

- The normal suite reads FSharp.Core, FSharp.Compiler.Service, FSharp.SystemTextJson and four fixtures.
- I ran it once by hand over 84 F# DLLs of about 35 packages: 15,909 names, and nothing missing but #2201's 46. The test stays as an ignored one, for a folder in `BORZOI_READER_NAMES_ROOT`.

What `main` lacks:

| Library | Names |
|---|---|
| FSharp.Core | 32 array types, 2 `byref`s, `nativeptr`, `ilsigptr`, `voidptr`, 13 numbers with a unit; 46 units (#2201) |
| FSharp.UMX | 8 types with a unit |

## How I know

- **`signature_only_type_grid`** (new): 1,426 answers right over 490 files, none wrong. It crosses how the type is defined, where it's declared, what else has the name, the order of the `open`s, and 17 uses. In expressions, patterns and unrelated names, what we say is exactly what we say with a type that isn't public in its place.
- **`name_env_grid`**'s list of names that the reader denies by mistake (`KNOWN_DENIALS`) is now empty. 20 lines of its manifest moved: for `byref`, `ilsigptr`, `nativeptr` and `voidptr`, we said that nothing has the name. Now `voidptr` is right, and the others, written without their argument there, get no answer with a reason.
- **Real projects:** in the whole-project check, 26 uses of `int`, `int64` and `byref` that had no answer on `main` now have F#'s (8,244 right answers in libraries became 8,270), and nothing diverges. Knowing `int<'m>` is what settles `int`. So 21 lines left `project_corpus.txt`. In the same way, 15 gaps on `byref`, `inref` and `nativeptr` left `resolve_corpus_diff.txt`. No line was added to either.
- **`library_type_paths`**, which `main` gained with #2126, failed on the array types at first. We were right: F# prints ``[,]`` as `array2d` (`NicePrint.fs`), and the test compares printed names. I taught it that spelling, and each of its places must now answer one of these types.
- **`assembly_open_attributes.txt`**, which `main` gained with #2542, lists the declarations that F# has and the reader lacks. 51 lines left it: FSharp.Core's 50 types and `Tagged` in our own fixture. None was added.
- **`doc_id_fsharp` manifests:** in nine FSharp.Core versions, up to 50 `miss` lines each became hits. No other kind of line moved.
- **Each part undone on its own:**

| What I undid | What failed |
|---|---|
| The reader lists no such type | all three tests (40, 57 and 20 failures) |
| They're listed as abbreviations | 209 in the grid, and `name_env_grid` |
| Lookups for expressions find them | 34 in the grid |
| Folding an opened module adds them | 120 |
| An `[<AutoOpen>]` module hides a name through one | 6 |
| An opened module with one hides everything | 74 |
| An opened module's type hides nothing | 3; with another number of arguments, 48 |
| An `[<AutoOpen>]` module's type hides nothing | 3; with another number of arguments, 48 |
| The same, against an earlier file's type | its own test |
| One takes part in a path through its module | its own test |
| One counts among the values, or by its number of parameters | its own test |
| Constraints aren't read on them | its own test |
| A signature that mentions one may hide a unit | **nothing** |

The last one only declines more, as `main` does, so no test can show a wrong answer without it. Eight parts passed at first, and I wrote tests for seven of them.

## What the subagent tried and found

One fresh subagent wrote about 42,000 uses of its own. It found that my first design was wrong: I'd listed these types as abbreviations without a target. That lost right answers in real code, such as `string 3` and `Guid.NewGuid ()` after `open FSharp.UMX`. The new kind of entity comes from that.

I ran all of its programs again on the final design and on `main`:

- The only new wrong answers are 72 that come from #2212.
- The set that looks like real code with FSharp.UMX loses nothing.
- The right answers that are lost are all on the type's own name, with two references that both have it or an opened module that holds it.

## Checks

I rebased this after I'd first handed it over, because `main`'s #2542 conflicted with it. In `fsharp_pickle_merge.rs` both change one struct, and I kept both sides. The manifest of #2542's new test also needed an update (see "How I know").

| Check | Where | Result |
|---|---|---|
| `cargo fmt --check`, clippy on the workspace, featureless clippy (assembly, sema), strict rustdoc | the final commit | pass |
| The reader's tests (`assembly_entities_diff`, `reader_names_diff`, `signature_attribute_grid`) | the final commit | pass |
| `project-corpus-gate.sh` | the final commit | all 8 steps pass |
| The sweep `resolve-corpus` | the final commit | pass |
| Assembly tests | before I updated that manifest | 596 + 503 pass |
| Sema tests | before I updated that manifest | 377 + 1,953 pass, and 1 fails: `assembly_open_attributes.txt` still listed the 51 types |
| LSP tests | `6688e481` | 1,274 + 829 pass |
| The other 12 sweeps for sema and the LSP | `780c3559` | pass |

The LSP tests and the other sweeps are left to CI on this base. `main` has since gained #2552 and #2556, two parser changes; the branch merges with them cleanly.

Also:

- The test suites ran in the `gate` profile (optimised, with debug assertions), not the default one.
- The project check, a sweep and `library_type_paths` each failed once on the way here. The reasons are above: two manifests that improved, and the array types' printed names.
- One earlier sema run was killed for lack of memory while other runs were going.
- The breakages and the replay of the subagent's programs ran on earlier versions of the same code, and weren't run again.

## Not checked

`InternalsVisibleTo` with an internal type of this kind.

## Worth an issue

- An abbreviation at the end of a path whose target the reader can't decode: found while reading the code, not worked out.
