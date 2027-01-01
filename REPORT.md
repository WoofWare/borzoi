# Our answers at every name, over random projects (#1946): where it stands

**Commit:** 11b42a984 on `claude/our-answers-at-every-name-1113`, on top of `rec-patterns` (50bdcb035),
on `main` at d6fdcd59b. **Stopped early to save quota.** The test is written and passes. It hasn't had a
second reviewer since I reworked it, and the full suite hasn't run on it.

## What it does

`random_name_answers` writes 200 random projects where nearly every declaration takes one of three names.
It uses each name at many places, as an expression and as a pattern, and holds our answer to F#'s. In four
projects of five the names are a library's too, and those are compared by assembly, path, kind and number
of type parameters. It takes 30 to 60 seconds.

**It finds the bug with #2601 undone:** 53 more wrong answers, all in patterns, in 22 projects.

## What it found

54 wrong answers of five kinds, listed in the test with their causes. They're on `main`, and F# accepts
most of the programs, reduced. I checked each cause with pairs of small programs:

| Cause | Answers | Issue |
|---|---|---|
| An `[<AutoOpen>] module private` of an earlier file is open in its own namespace; we ignore it | 44 | #2534 |
| `open W` inside `module W` doesn't mean that module: F# takes an earlier `W`, or reports an error. We take the one around it | 7 | none found |
| In a file's second `namespace global` part, an auto-opened module of the first part beats that part's types; we say the type's | 1 | none found |
| An `open` in a `namespace global` part holds in the file's later parts | 1 | #2223 |
| Of a namespace's two types of one name the later is private: an `open` brings the other; we keep an older value | 1 | none found |

Three more kinds turned up in earlier versions of the projects, and aren't in the 200 now:

- `module R = G` beside a real `module R`: after `open H.R` we forget `R`'s active patterns and name the
  library's case. No issue found.
- In `namespace Microsoft`, `open R` takes an earlier file's `Microsoft.R` before a nearer `R`. No issue found.
- Two types of one name with different numbers of parameters, the later a union: we name the library's
  case where F# names the earlier type's constructor. No issue found.

## What the reviewer found

One fresh reviewer read an earlier version. It couldn't tell the cases of one active pattern apart, it
accepted three wrong orders that they planted, and three of my five explanations were wrong. I fixed all
of that, and it now catches all four planted changes. Nobody has reviewed the reworked version.

## Not done

- The planted changes were last run one generator tweak and one rebase ago. Only the clean run and the
  run without #2601 are on the final version.
- Clippy, docs, the harness's `hostile` tests and the full sema suite haven't run on the final version.
  `cargo fmt --check` passes.
- More projects than 200 give more wrong answers, which I haven't sorted.
- The projects have no case with a field, no name bound inside an expression, no dotted name in a probe,
  and no `rec` module.
