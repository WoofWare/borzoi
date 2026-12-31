# Accept a type parameter's own header where F# moves it

**The commit:** `e385b86` on `claude/accept-renamed-type-parameters`, on top of `main` at 39acbb9. It changes the project comparison only (`crates/corpus-diff`), nothing that a user runs.

**All 14 of these false alarms in the study are gone.** With the change, Prime (6), B2R2 (4) and FSharpx.Collections (2) have no wrong answers left. FSharpLint loses its 2 and keeps 1, which is a real one (#2156).

## What it does

```fsharp
type A<'K>() =
    interface System.IEquatable<'K> with
        member _.Equals(a: 'K) = false      // F# says that this 'K is declared here; we say on the first line
```

- **F#'s rule** is in the comment at the top of `moved_type_parameter.rs`. `TcSimplePat` (`CheckPatterns.fs`): where a parameter is annotated with a bare `'K`, and its slot already expects a type variable, `typedTp.SetIdent(untypedIdent)` gives the variable the annotation's name and place. So it happens in an interface's implementation, `override` and `default`, for that one member or accessor, and the last such annotation wins.
- **We work out that one place from the source.** The parameter goes back to its header only if F# gave exactly that place, inside that member, and F# also has the parameter declared in that header. Any other difference still counts as wrong.
- It's done for the project's own text and for the edited copy that the handlers are asked about.

## What it doesn't cover

These are still shown as differences if we answer:
- a move by a lambda or by an object expression (#1857), as it moves the place for the whole `let` or member around it;
- a member in an augmentation (`type A<'K> with`): F# places it in the original type's header, which can be in another file. We give no answer there today;
- an annotation written `^K`, or in backticks. I found no real code like that.

`resolve_real_project_diff` in the `borzoi` crate has a comparison of its own, which I didn't touch.

## How I know

- **A grid checked by F#:** 10 kinds of member by 19 shapes of parameters, one property with both accessors, and a few members with two type parameters. It fails unless F# moves the parameter exactly where the code says, and every record ends up right.
- **It accepts nothing else.** The test takes F#'s answers and changes them: each moved `'K` is put at every other `'K` of its cell in turn, and the records get another kind, name, file, start or end, or a place outside the member. Every one must be left as it is.
- **A second test** runs the whole comparison on a small project, with the edited copy.
- **I undid 20 parts of the change, one at a time, and a test failed each time.** They include both places in `lib.rs` that call it.

## What the fresh subagent found

It ran about 45 small programs. It found none where the change hides a wrong answer that we give today.
- **A real mistake, fixed:** in an augmentation the change used the augmentation's own header, but F# uses the original type's. Now it leaves augmentations alone, and the grid has them.
- **Missed, fixed:** `((a: 'K): 'K)`, where F# uses the inner annotation.
- **Not tested, fixed:** the two calls in `lib.rs`, a use after the member, the other accessor of a property, and `override` in an object expression.
- **Slow, fixed:** it went through every record for each move. Now it looks them up by place. I haven't timed the new version on the subagent's file of 3,000 types.
- **Left as it is:** `^K` and backticks, above.

## Checks

| check | result |
|---|---|
| `cargo fmt --check` | passes |
| clippy, whole workspace, `-D warnings` | passes |
| strict rustdoc for `borzoi-corpus-diff` | passes |
| all tests of `borzoi-corpus-diff`, with those that need F#, as CI runs them | 188 pass, none fails |
| `project-corpus-gate.sh resolution` | passes: no wrong answers, and no line of the manifest moves |

**Not run:** the other steps of the gate, and `corpus-sweeps.sh`: nothing outside this crate changes, and no other crate uses it. The three tests that CI leaves out (`project_corpus_resolution_diff`, `explain_token_at_position`, `deep_…`) weren't run either.

**How I got the 14:** the change on top of the study's build, by name only, on those four projects.

## Follow-ups

- #1857 is still open. With this change, an object expression's or a lambda's move is the only kind that I know of in ordinary code that still shows as a difference.
