# #108, part 2: patterns that a library opens itself

Branch `claude/self-opened-active-patterns-108`, one commit on top of part 1
(`claude/library-active-patterns-108`): `d35d745dee2663db772418f0d4419e6927535351`.

## What it claims

If a pattern's head has the name of an active pattern that any referenced library
opens itself, the names under it get no answer. They were read as new names, which
is wrong wherever the library's pattern takes them as parameters.

It gives no answer from such a pattern, and doesn't ask whether F# finds it. The
exception is a head that borzoi finds in the project's own declarations, or in a
pattern that the project opens.

"Opens itself" is `[<assembly: AutoOpen("Library.Patterns")>]`, or an `[<AutoOpen>]`
module in a namespace that some library opens, in no namespace, or in another such
module. A pattern that the reader couldn't read counts too, by its name. I know of
no library that shows that last one, so no test covers it.

## Codex's two findings

Both are in the test, and neither gives a wrong answer now.

- **A nearer pattern.** Under a parameter `(|Case|)`, there is no answer. Under a
  local definition, or the file's own, borzoi answers as F# does.
- **Two libraries, one namespace.** The test builds a second library, with a
  pattern in a namespace that the first one opens. F# doesn't see it. The name
  under it gets no answer.

## What it costs

In the project gate's six projects, **4 of 18,489 answers in the project itself are
lost, and all of them are `KeyValue`**: two uses, `KeyValue (k, v)` in
WoofWare.Incremental and `KeyValue (_, assemblyRef)` in WoofWare.PawPrint. No
answer about a library is lost, and nothing diverges.

**It needn't cost anything, and FSharp.Core needn't be a special case.** If every
self-opened pattern of the name takes no parameters, its argument is a new name
whichever one F# finds, and it was already read as one. So the rule could decline
only where one of them may take a parameter. That needs no order of scopes, only
part 1's count. `KeyValue` and `Failure` take none. I haven't put it in, since you
asked for the plain rule first: tell me if you want it.

## How I know

`library_active_patterns_diff` adds the self-opened module to part 1's grid, with
every way of defining a pattern, each other way that a library can open a module
itself, and the cases above: 7,502 names, none wrong but those pinned.

Undoing each part fails the test: the rule (274 names), the exception for what the
project settles (6), and each place that a library opens: its own namespaces (4), one
that it shares (2), no namespace (2), and a module inside another (2).

## What the subagent found

It read the branch with neither my reasoning nor the reviews, and ran about 200
programs. No wrong answer comes from this change.

- **Weak tests.** It took out four of those five places, and the test still passed.
  Each has a row now, and the test checks what F# says in it too.
- **The commit message claimed too much.** Names that are applied inside an argument, as
  in `Above (Foo 3) x`, are still read as patterns (#2168). The message now says that
  borzoi declares no names there.
- A pattern that shares its compiled name with another function has no F# name here, so
  the rule misses it. #2171 closes that, and lands before this.
- A library that names the project in `InternalsVisibleTo` can open an internal module
  for it. borzoi doesn't see those, here or under an ordinary `open` (#999 is near it).
- **Lost answers: the patterns that take no parameter.** It came to the rule above by
  itself, and points at `Failure msg` and `Lazy x` beside `KeyValue`.
- borzoi doesn't find some of the project's own patterns, such as one in a nested
  `[<AutoOpen>]` module. If a self-opened pattern has the name too, the names under it
  lose their answer.

## Known wrong, pinned

- A module's own `let (Case a r) = …` is still wrong, as you're filing. The review found
  that it reaches other files too: after an `open`, a use of `a` there goes to the value
  that doesn't exist.
- borzoi doesn't know a parameter that is written `(|Case|)` as a definition at all. It
  gives no wrong answer for it here. Worth an issue.

If borzoi couldn't read a library's list of what it opens, or one of its types, it
can't know every name, and it still reads the names under an unknown head as new.

## Checks

- `cargo fmt --check`, the new tests and the undo checks: pass on this code.
- The project gate's first step (`resolution`): its manifest moves by the lines behind the
  four lost answers, and by no others. I regenerated it before moving the branch onto the
  new part 1. That step passes on the new part 1 by itself.
- **Not finished:** Clippy, strict rustdoc and the whole `borzoi-sema` suite. I run them
  after #2197's and part 1's, and I'll update this report.
- **Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and
  `borzoi-oracle-harness`, the `sema` and `lsp` sweeps, and the gate's other steps.

## Not checked

- No subagent has reviewed the version with the new rows.
- `cst`, `msbuild`, `nuget` and `print` tests: nothing they use changed.
