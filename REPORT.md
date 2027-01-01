# Read a signature that uses an undeclared type in an attribute's argument (#2540)

**The commit:** `85e1070` on `claude/attribute-argument-type-2540`, on top of `main` at 870379e.

**B2R2's BinGraph gets 347 right answers back, and no wrong one:** 6,558 → 6,905 right, 4 → 4 wrong, 2,946 → 2,599 without an answer. Measured with the study's harness, with and without the change.

## PR text

TITLE: Read a signature that uses an undeclared type in an attribute's argument (#2540)

```fsharp
type Level = | Low = 1 | High = 2
type IPrinter =
    abstract Print: [<Optional; DefaultParameterValue(Level.High)>] level: Level -> unit
type Printer() =
    interface IPrinter with
        member _.Print level = ()
```

For this library, F# writes `Level` in the attribute's argument as a type that the signature never declares. We threw the whole signature away for that, as for `B2R2.Core.dll`, so every project that references such a library lost answers. F# reads it, and warns only if FS3186 is turned on.

Now such a type is fine in an attribute's argument, where nothing but the constant is used. Anywhere else it's still an error. The list of a library's names also gave up on any undeclared type. Now it does so only for the class of an attribute that it reads (#1365).

**B2R2's BinGraph gets 347 right answers back, and no wrong one.**

## What was wrong, and what we do now

```fsharp
type Level = | Low = 1 | High = 2
type IPrinter =
    abstract Print: [<Optional; DefaultParameterValue(Level.High)>] level: Level -> unit
type Printer() =
    interface IPrinter with
        member _.Print level = ()
```

- **F# writes `Level` in the attribute's argument as a type that the signature never declares.** We threw the whole signature away for it. F# reads on, and warns only with `--warnon:3186`.
- **The issue leaves one condition out:** it takes a class that implements the interface. With the enum and the interface alone, the signature is complete. An attribute of the library's own on the assembly leaves such a hole too.
- **Now that's fine in an attribute's argument,** and still an error anywhere else. Nothing in borzoi looks at a type in an argument, only at the constant.
- **There was a second refusal behind the first.** The list of a library's names (`pickled_rows`) gave up on any undeclared type. Now it does so only if the type is the class of an attribute that it reads: on a type, a value or the root. That case is #1365, and it stays as it was.

## How we know

- **Against F#:** the program above is now in `existence_env`, whose names the test compares one by one with F#'s. Without the fix it fails with the issue's own error, `osgn tycons slot 43 was never linked`.
- **The decoder:** `a_type_in_an_attributes_arguments_may_be_unlinked` tries a positional and a named argument, each alone, and with another use of the slot before it or after it. Only the argument alone is accepted.
- **The names:** a test puts an undeclared class on the root, a namespace, a type and a value. Each is refused. Without any, the names are all there.

## Checks

| check | result |
|---|---|
| formatting | passes |
| Clippy, whole workspace, and `borzoi-assembly` and `borzoi-sema` without features | passes |
| strict docs of `borzoi-assembly`, with and without features, and of the workspace | pass |
| all tests of `borzoi-assembly` | 1,108 pass, none fails |
| all tests of `borzoi-sema` | 2,330 pass, none fails |
| the 5 sema sweeps that have a manifest | all pass, and no manifest moves |
| `project-corpus-gate.sh resolution`, `assembly-projection` and `existence-index` | pass. The last compares the names of 1,135 assemblies with F#'s |
| undoing 7 parts, one at a time | a test fails each time |

The sema tests ran on 870379e, the rest on `main` at 70531a8. The measurement on BinGraph is from ba7d25d, with the same code. Two undo checks found no failing test at first, so I added one that covers both.

The other five steps of the gate pass as well, on 870379e. **Not run:** the other sweeps, the tests of `borzoi`, and codex.

## It doesn't cover

- **An undeclared *class* of an attribute:** we still can't list such a library's names (#1365).
