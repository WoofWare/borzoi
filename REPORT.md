# Report for #2470: don't generalise a type that an unknown argument fixes

Commit: `f9c708a67e9dfb315442393a7f4aaaea28657bbf` on `claude/unknown-argument-types-2470`, one commit on `main` at `7a210822`.

**It wins a little instead of costing anything:** in the pinned corpus, 5 more answers with each file alone and 1
more by directory. The project corpus doesn't move.

**It needn't wait for #2081**, which is paused. It merges cleanly with `main` at `6688e481` (I checked the merge, and
didn't run the tests on it). Whichever of the two lands second needs a rebase: they conflict in `unify.rs`, `decide.rs`
and `values.rs`. With the branches for #2471, only the generated `infer_corpus_dump.txt` conflicts.

## The bug

```fsharp
let all (e: System.AggregateException) = Seq.toList e.InnerExceptions
```

We said `list<'a>`, and F# says `list<exn>`. F# matches the property's type with `seq<'T>`, which fixes `'T`. We
don't know the property's type. We already marked the *argument's* type as unknown, but not `'T`, so we took `'T` for a
type variable that was still open.

## The fix

- A type variable that must be a subtype of something now remembers what: here, the argument's variable remembers
  `seq<'T>`. When a variable becomes unknown, the variables in what it must be a subtype of become unknown too.
- That made more types unknown, and we gave up on some ordinary code because of it, such as
  `match Seq.tryHead e with Some v -> …`. So a `match` and a `let` pattern now give up only if the pattern would
  give an unknown part a shape (`Some 1`, `Some (a, b)`). If it only names the part, nothing depends on it. This is
  where the extra answers come from.

## Tests

`infer_unknown_argument_diff` combines 19 arguments, 30 calls and 25 uses of the result: 14,250 programs, none
wrong. The issue asked for this test. Two more tests pin the types that we must still give after a `match` and after a
`let` pattern.

**Undone one by one:**

| Undone | Result |
|---|---|
| A bound isn't recorded | caught |
| A bound's variables aren't made unknown | caught |
| Bounds are lost when two variables are joined | caught |
| The newly unknown variables may still be generalised | caught |
| A `match` gives up if anything is unknown, as on `main` | caught |
| A `let` pattern does, as on `main` | caught, by a test I added for it |

**I couldn't show that one thing is needed.** If a `match` or a `let` pattern *never* gives up over an unknown part, no
test fails, neither mine nor the ones for `match`, `let`, lambdas and operators. The grid even publishes 56 more
functions, all right. `main` already has both checks and I only narrowed them, so I left them in. Dropping them could be
a small step of its own, after a proper hunt.

## The hunt

A fresh subagent generated about 89,000 functions against an earlier version of this commit. It found **no new wrong
answer**. I ran its programs again on the final code and on `main`:

| | `main` | This change |
|---|---|---|
| Wrong answers | 2,139 | **139**, and `main` gives all of them |
| Right answers | 202,605 | 202,319 (829 lost, 543 won) |

F# rejects the lines that the 139 are on. The ones that the subagent read look like #2081. What we lose is 0.4% of the
right answers in random code that is full of unknown types. The corpus, which is real code, gains.

It found four things that `main` answers and that version didn't:

| Lost | Now |
|---|---|
| `match Seq.tryHead p with Some v -> 1 \| None -> 2`, and whatever is in the arms | answered again |
| `s` in `let (a, b) = (Seq.head p.InnerExceptions, s) in …` | answered again |
| The result of `first (t1 p) 1`, where `first (xs: seq<'a>) (y: 'a) = y` and `t1 (xs: seq<'a>) = Seq.head xs` | **still lost** |
| The result of `first kints 1`, where `kints` is a list from an earlier `let` | lost on purpose: F# could make `'a` `obj` |

I don't know why the third is lost: no type in it is unknown. It doesn't show up in the corpus.

The cost hasn't changed: it timed ten shapes with up to 3,000 repeats each.

## The manifest

`infer_corpus_dump.txt` changes in 19 files. Four gain answers: `NameResolution.fs` 1, `ILChecker.fs` 2,
`effects.fs` 1 (also by directory) and `tailcalls.fs` 1. No file loses any. In the others the count is the same, and
only the recorded reasons why a function is incomplete have changed: I compared the full dumps.

## Checks

| Check | Result |
|---|---|
| `cargo fmt --check`; clippy for the workspace, and for `sema` without features; docs | pass |
| `cargo test -p borzoi-sema --lib`; `-p borzoi-oracle-harness` | 377 passed; the harness passes |
| `cargo test -p borzoi-sema --test all`, in two halves | 1,508 and 432 passed |
| Sweeps `infer-corpus-diff`, `infer-corpus-dump`, `infer-incremental`, `infer-extension-damage`; the census | pass |
| `project-corpus-gate.sh resolution` | passes; its manifest doesn't move |
