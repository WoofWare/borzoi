# #108, restarted: a name that a library's pattern may read as a parameter gets no answer

Branch `claude/library-pattern-parameters-withheld-108`, one commit on `870379e`: `1ac20949d154c94bee62ebcbab765337182e3513`.

This restarts `claude/library-active-patterns-108`, which took three Codex rounds, with the
claim of `VERDICT.md` on `claude/cloud-notes-108-108`. It has had none yet.

**Decided: this isn't merged, and has no review.** The branch stays as it is, and the issue open.

## The comment for the issue

> **What is left here is one narrow case, and we've found no real code that has it.**
>
> A library's active pattern can take more parameters than its definition writes:
>
> ```fsharp
> let (|Above|_|) (limit: int) : int -> unit option = id (fun n -> if n > limit then Some () else None)
> ```
>
> We go by what the definition writes, so we can take an argument that is a parameter for a new name.
>
> **The fix for #1989 (#2185) covers most of it.** Every argument of such a pattern but the last gets
> no answer now. So in `SpecificCall rightPipe (None, _, args)`, `rightPipe` has no answer, where it
> used to be taken for a new name.
>
> **What is still wrong** is the last argument, as in #2172: a partial pattern that returns a `unit option` or a `bool`, writes fewer
> parameters than it takes, and is used without a result. In `match n with Above x -> x`, F# takes
> both `x` for an older value, and we take them for a new name.
>
> **How common it is.** Of 1,402 partial patterns in 191 DLLs of real packages, none that other code
> can use has this shape. The only public one that writes fewer parameters than it takes is
> FSharp.Core's `SpecificCall`, and it has a result. The projects that CI checks use no such pattern.
>
> **A fix exists and isn't merged,** because of that: `claude/library-pattern-parameters-withheld-108`
> (`1ac20949d`), about 60 lines. It gives no answer for these names, and changes no other. All its tests
> passed on `main` at `870379e66`. It wasn't reviewed.
>
> If #2172 is fixed for a library's patterns too, nothing is left of this issue but what it says about
> reading the count.
>
> Nor is either of these covered: #2168, and an or-pattern that repeats a name where one of the two is
> a parameter.

## The cost first

**No real project that I have gains or loses an answer,** so I'd leave the issue open and not merge
this. It is right as far as I can tell, and small, but it serves code that I couldn't find.

- **`main` already has no answer for nearly all of these names.** The fix for #1989 (#2185) gives none
  for an argument of such a pattern that comes before the last one. (The commit message on the branch
  and a comment in its test say #2172 there. **That is wrong:** #2172 is open, and is about the last
  argument, which is what this fixes for a library's patterns.) That covers 39 of the 45 names in the test that
  may be parameters.
- **What is left** is a partial pattern whose result is left out, for a `unit option` or a `bool`, and
  whose definition writes fewer parameters than its type takes:

      let (|Above|_|) (limit: int) : int -> unit option = id (fun n -> …)
      match n with Above x -> x      // F#: the older `x`. `main`: a new one

- **No library of the 191 DLLs has one.** They have 1,402 partial patterns. One that other code can
  use writes fewer parameters than it takes, `SpecificCall` of FSharp.Core, and it has a result.
- The gate's projects (411 files) use no such pattern. The one use with a name that I found is
  in `ProvidedTypes.fs` (`SpecificCall rightPipe (None, _, …)`), and `main` gives no answer there.

It is about 60 lines of product code, a third of them the switch for the test.

## What it claims

- A name that the pattern's type says may be a parameter, beyond those that its definition writes,
  gets no answer.
- **No new wrong answers.** Everything else about how a use is read is `main`'s, so a wrong count can
  only take an answer away.

What `main` gets wrong and this leaves:

- The case at the head of such an argument (#2168).
- An or-pattern that repeats a name, where one of the two is a parameter.
- A dotted head, and a pattern that a library opens by itself.

## How

The reader counts the functions that the pattern's method returns (`FSharpFunc`, by name only). That is
`ActivePatternShape::unwritten`. Where `main` splits the arguments of a partial pattern with one
case, it marks that many of them after the written ones as undecided, as it does elsewhere.

## How I know

- `a_name_that_may_be_a_parameter_gets_no_answer`: 19 patterns, over how many parameters each
  writes and takes, its result, and the ways to write one, in each use that F# accepts. Every name that
  may be a parameter has no answer, and every other has F#'s. By the definition alone, six would be
  wrong.
- `a_count_only_takes_answers_away`: 28 patterns with one to four arguments, each of 26 kinds in each
  place, in 11 surroundings, among them or-patterns, cases hidden by a function, a shared compiled
  name, `|A-B|_|`, and a file that reads what another exports. With the count and without it, every
  answer is equal or gone: names, types, members and new names. 5,111 of 149,794 go.
- **Against a real build of `main`:** without the count, all 149,794 answers are `main`'s.

Undone one at a time, each part fails a test: the count, leaving out patterns that always match,
the limit of how many are marked, and the mark where there is one argument more than the
definition writes.

## The other claim

The brief forbids opening issues, so here is the text for the one about a later `open`:

> **A later `open` may hide a library's active pattern.** After `open A` and then `open B`, where `B` has
> something that we can't read, a pattern of `A` may not be the one that F# finds. We still split its
> arguments by `A`'s count. They should have no answer, as a name does after such an `open`. Part of #108.

Part 2 (`claude/self-opened-active-patterns-108`) rested on the old branch, and I haven't moved it.

## Checks

All on this commit:

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without features) and
  strict rustdoc: clean.
- `borzoi-sema`: all pass (377 library, 1,951 others, 4 doctests).
- The project gate's first step (`resolution`): passes, and its manifest doesn't move.

The comparison with a real build of `main` is from before the last rebases, which had no conflict.

**Left to CI:** the tests of the other crates, the `sema` and `lsp` sweeps, and the gate's other steps.

No subagent and no Codex round has read it.
