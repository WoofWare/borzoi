# Name environment, phase A: first short version

27 December 2026. Work in progress: numbers may still move. Spike: `claude/name-environment-spike` at `907d14ebd`, on `origin/main` 73ae41f0. This version answers question 1 and half of question 2, on the six projects of the whole-project gate. The cost, borzoi's own F# projects and the runs over compiled libraries are still to do.

## So far

F# records 39,067 comparable uses in the six projects.

| | Uses |
|---|---|
| Right today, and by the replay | 24,719 |
| Right today, and lost by the replay | **0** |
| Declined today, right by the replay | 5,663 |
| Declined today, and the replay finds the type but not which of its overloads | 117 |
| Wrong by the replay | **0** (`main`: 0) |
| Names under a mark | **134** (92 an extension member of the name, 42 an abbreviation that the reader can't follow). `main` declines all of them today |
| Record labels, which F# settles by the type expected | 638 (`main` declines them too) |
| Right today, and not in the tables that the spike copies | 1,934, all type parameters |

Every reference is read in these six, so this says nothing yet about projects with an unread one.

## Why I believe it, so far

- The random projects of the study: 0 wrong in the last runs of a few hundred.
- With one fault put in at a time, each run of the same 26 projects finds wrong names: modules before types in a pattern (4), types not sorted (4), a value at a path's head not first (5), `open` of only the newest module (8), values before types in a container (1).
- F#'s own tables at 795 uses, key by key: about a million keys equal. The rest are being sorted by cause. So far each cause is a fact that our reader lacks or a stage of checking that I haven't copied.
- The order of import equals F#'s for all six, packages included. It needed one rule that the study didn't have: everything in the primary assembly's folder counts as framework.

## Already worth knowing

- **A reader fault that `main` has today:** a library's `[<AutoOpen>]` is taken from the IL, which has the implementation's attributes, where F# goes by the signature. In `Fantomas.FCS`, `Position` and `TaggedText` are opened by mistake, with some hundred values.
- The reader lacks `float<'m>` and the other numbers with a unit, `byref`, `nativeptr`, `voidptr` and `ilsigptr`. The spike adds them by hand.
- The existing oracle passes no `--targetprofile`, so F# takes `mscorlib` for the primary assembly, and imports in another order than a real build.
