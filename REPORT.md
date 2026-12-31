# Accept a type parameter's own header where F# moves it (fourth version)

**The commit:** `b1e83fa` on `claude/accept-renamed-type-parameters`, on top of `main` at 7ffdad0. It replaces 941d6c7. It changes the project comparison only (`crates/corpus-diff`) and adds the grid's row to `boundaries.tsv`: nothing that a user runs.

**New in this version:** only the small project's test. It now asserts that the handlers are asked about the moved `'K` in the edited copy, at its new places, and it fails if the code uses the original tree there. I ran the three tests of this file, formatting and clippy again; the rest is from 941d6c7, on the same base.

**In the version before:** only the grid's test. Known differences (#1857) are now excused cell by cell, not by a range. A cell must differ exactly if it holds an object expression whose member F# moves `'K` to, and nothing else may, so the test fails once #1857 is fixed. I put a difference into an augmentation cell and into the property cell, and took one away from an object cell: the test failed each time.

**All 14 of these false alarms in the study are still gone**, measured again. Prime (6), B2R2 (4) and FSharpx.Collections (2) have no wrong answers left. FSharpLint loses its 2 and keeps 1, which is a real one (#2156).

## What it does

```fsharp
type A<'K>() =
    interface System.IEquatable<'K> with
        member _.Equals(a: 'K) = false      // F# says that this 'K is declared here; we say on the first line
```

The parameter goes back to the type's header where all of these hold:
- the use lies in a member that implements an interface, or says `override` or `default` (for a property, in that one accessor);
- F# placed it at an annotation, on a parameter of that same member, that is just the type's `'K`;
- the member has no `'K` of its own;
- F# has the parameter declared in the header as well.

F#'s rule (`TcSimplePat`, `CheckPatterns.fs`) is in the comment at the top of `moved_type_parameter.rs`.

**The three odd shapes from Codex's round:** in my grid F# moves nothing for any of them, so the first version predicted a move that doesn't happen. They are `((a: 'K, b))` for the slot `('K * 'K) -> int`, a slot of type `Id<'K>`, and `((?a): 'K)`. The rule now has nothing to say about them. For the slot `'K * 'K -> int`, F# rejects the double brackets.

## What it doesn't cover

These are still shown as differences if we answer:
- a move by a lambda or by an object expression (#1857), as it moves the place for the whole `let` or member around it;
- a member in an augmentation (`type A<'K> with`): F# places it in the original type's header, which can be in another file. We give no answer there today;
- an annotation written `^K`, or in backticks. I found no real code like that.

**What it accepts that F# doesn't do:** with `(a: 'K) (b: 'K)`, F# always says the second. A record that said the first would now be accepted too. It names the same parameter.

`resolve_real_project_diff` in the `borzoi` crate has a comparison of its own, which I didn't touch.

## How I know

- **It accepts nothing else.** A new test, which needs no F#, takes a file with every kind of member and says that each `'K` in it is declared at every `'K` in turn. Only the places above may change. Among those that must not are another member, a return type, a body, a lambda, an object expression, `'K list`, the other accessor, an augmentation, and `member _.M<'K>(a: 'K)`.
- **A grid checked by F#:** 10 kinds of member by 22 shapes of parameters, one property with both accessors, and a few members with two type parameters. Every record ends up right, and those that F# didn't move are untouched. Records with another kind, name, file, start or end are left alone too.
- **A third test** runs the whole comparison on a small project, with the edited copy.
- **I undid 20 parts of the change, one at a time, and a test failed each time.** One survived at first (a `'K` inside a larger annotation); I added `'K list` to the file for it.

## The fresh subagent

It looked at the first version only, as you asked for none this time. What it found there is still fixed: the wrong header in an augmentation, the untested calls in `lib.rs`, and the slow search. I haven't timed the new search on its file of 3,000 types.

## Checks

| check | result |
|---|---|
| `cargo fmt --check` | passes |
| clippy, `-D warnings`: this crate now, the whole workspace before | passes |
| strict rustdoc for `borzoi-corpus-diff` | passes |
| tests of `borzoi-oracle-harness`, which hold `boundaries.tsv` to the source | all pass |
| `detect-changes.test.sh` | passes |
| all tests of `borzoi-corpus-diff`, with those that need F#, as CI runs them | 189 pass, none fails |
| `project-corpus-gate.sh resolution` | passes: no wrong answers, and no line of the manifest moves |

For this version I ran formatting, clippy and tests for `borzoi-corpus-diff` on the new base. The other rows are from b32ca01, whose code outside the test is the same.

**Not run:** the other steps of the gate, and `corpus-sweeps.sh`: nothing outside this crate changes but the table, and no other crate uses it. The three tests that CI leaves out (`project_corpus_resolution_diff`, `explain_token_at_position`, `deep_…`) weren't run either. No codex, as you said.
