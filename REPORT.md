# Accept a type parameter's own header where F# moves it (seventh version)

**The commit:** `525ce28` on `claude/accept-renamed-type-parameters`, on top of `main` at ba7d25d. It replaces e4fccf5. It changes the project comparison only (`crates/corpus-diff`) and adds the grid's row to `boundaries.tsv`: nothing that a user runs.

**New in this version, for Codex's round 6:**

- **`member _.M< >(a: 'K)` is put back too.** It has a list of type parameters with nothing in it, so it has none of its own. `< .. >` is the same to us and to F#. Both are in the grid, crossed with all 22 shapes of parameters: 286 cells now, 242 before.
- **An error that names no file fails the grid as well.**

**The grid has a file for each owner** since the version before, because it was slow in one file. The three tests take 25 s here, on a machine that was busy with other tests. Codex measured 115 s before and 11 s after.

**Run again:** the three tests, Clippy on `borzoi-corpus-diff`, formatting, and an undo check for the empty list and one for a list that isn't empty. Each makes the grid fail. The rest below is from the versions before.

**All 14 of these false alarms in the study are still gone**, measured again with this version. No member among them writes a type parameter. Prime (6), B2R2 (4) and FSharpx.Collections (2) have no wrong answers left. FSharpLint loses its 2 and keeps 1, which is a real one (#2156).

## What it does

```fsharp
type A<'K>() =
    interface System.IEquatable<'K> with
        member _.Equals(a: 'K) = false      // F# says that this 'K is declared here; we say on the first line
```

The parameter goes back to the type's header where all of these hold:
- the use lies in a member that implements an interface, or says `override` or `default` (for a property, in that one accessor);
- F# placed it at an annotation, on a parameter of that same member, that is just the type's `'K`;
- the member writes no type parameters of its own;
- F# has the parameter declared in the header as well.

F#'s rule (`TcSimplePat`, `CheckPatterns.fs`) is in the comment at the top of `moved_type_parameter.rs`.

**The three odd shapes from Codex's round:** in my grid F# moves nothing for any of them, so the first version predicted a move that doesn't happen. They are `((a: 'K, b))` for the slot `('K * 'K) -> int`, a slot of type `Id<'K>`, and `((?a): 'K)`. The rule now has nothing to say about them. For the slot `'K * 'K -> int`, F# rejects the double brackets.

## Where it compares a type parameter's text

There are three places left, and none can accept more because of a quoted spelling. I asked F# how it names each one.
1. **The annotation against the header, both as written in the source.** Two spellings of one name differ, so we accept less. Two equal spellings are the same parameter: only the member's own list could give the name another meaning, and those members are left alone now.
2. **F#'s name for the record in the header against the header as written.** F# drops backticks that a name doesn't need, so ``'``K`` `` in the source never equals F#'s `K`. That accepts less: a type with such a header is left alone altogether.
3. **F#'s name for the moved use against the header as written.** The same, so less again.

- **A name that needs its backticks,** like ``'``my k`` ``, keeps them in F#'s records. It has one spelling everywhere, so it's accepted like `'K`, and rightly.
- **`^K`** isn't read as a name at all, in a header or in an annotation.
- **The program in Codex's finding doesn't compile.** F# reads the annotation in `member _.M<'``K``>(a: '``K``)` as the type's `'K`, as it does for `member _.M<'K>(a: 'K)`, and rejects both (error 17). A project with an error in F# isn't compared. The rule no longer rests on that.

## What it doesn't cover

These are still shown as differences if we answer:
- a member with a type parameter of its own (`member _.M<'A>(a: 'K)`), though F# moves the type's `'K` there too;
- a move by a lambda or by an object expression (#1857), as it moves the place for the whole `let` or member around it;
- a member in an augmentation (`type A<'K> with`): F# places it in the original type's header, which can be in another file. We give no answer there today;
- an annotation written `^K`, or in backticks. I found no real code like that.

**What it accepts that F# doesn't do:** with `(a: 'K) (b: 'K)`, F# always says the second. A record that said the first would now be accepted too. It names the same parameter.

`resolve_real_project_diff` in the `borzoi` crate has a comparison of its own, which I didn't touch.

## How I know

- **It accepts nothing else.** A new test, which needs no F#, takes a file with every kind of member and says that each `'K` in it is declared at every `'K` in turn. Only the places above may change. Among those that must not are another member, a return type, a body, a lambda, an object expression, `'K list`, the other accessor, an augmentation, and members with a type parameter of their own: of the same name, of another, and of the same in backticks. A type whose header is in backticks is there too.
- **A grid checked by F#:** 11 kinds of member by 22 shapes of parameters, one of them a member with an `'A` of its own, which must stay a difference exactly where F# moves `'K`; one property with both accessors, and a few members with two type parameters. Every record ends up right, and those that F# didn't move are untouched. Records with another kind, name, file, start or end are left alone too.
- **A third test** runs the whole comparison on a small project, with the edited copy.
- **I undid 21 parts of the change, one at a time, and a test failed each time.** One of them is leaving alone only a member whose own parameter is called `K`.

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

Clippy on the whole workspace, `borzoi-oracle-harness`, `detect-changes` and the gate are from b32ca01: the code since then only accepts less. The rest is from this version, on the newest `main`.

**Not run:** the other steps of the gate, and `corpus-sweeps.sh`: nothing outside this crate changes but the table, and no other crate uses it. The three tests that CI leaves out (`project_corpus_resolution_diff`, `explain_token_at_position`, `deep_…`) weren't run either. No codex, as you said.
