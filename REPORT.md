# The copied name environment over random projects: report

31 December 2026. Branch `claude/name-table-projects`, one commit, on top of `claude/name-table-module`: `7a6153375458f09d8bc636874d4acc2266270d8f`. Tests only.

**Moved.** The branch is now based on `main` at `648a77b90`. Its change is line for line what it was as `76a3bfdac`. Alone on the new base, it passes fmt, clippy on sema and the harness, and the tests of the model, the oracle and the hostile inputs' table. The other checks below ran before the move; the last branch's report has the full ones for the stack.

**Known to be wrong here, and fixed further up the stack.** An active pattern that a class binds for itself (`claude/name-table-libraries`); and, in `claude/name-table-programs`, measures among an abbreviation's parameters, operators by their spelling, exceptions that open themselves, and two declarations of one name.

## In short

- A generator writes projects of two to four files in which nearly everything wants the same five names. At each name that F# looks up, all of the model's tables have what F#'s have.
- 1,000 projects: F# accepts 936, and none of their 315,000 entries differs. At the names that every project has for this, nothing is unknown.
- With the forms that the model doesn't follow mixed in, F# accepts 859 of 1,000. What the model still says it knows, 191,000 entries, is right.

The normal suite runs 200 and 100 projects, in under a minute. `BORZOI_NAME_ENV_SEEDS` runs more.

## What the projects have

Namespaces in several parts and files, `namespace global`, nested and `[<AutoOpen>]` and private modules, `open` and module abbreviations of paths that may lead nowhere, classes, interfaces, unions, records, enums, delegates and structs with up to two type parameters, private types and representations, `[<RequireQualifiedAccess>]`, abbreviations of types, tuples and functions, `and` groups, exceptions, values, literals and active patterns, alone or in `let rec`.

They don't have, and the small programs do: attributes by other names, constraints, exceptions with members, names in backticks, and `private` at the head of a file.

An `open` or abbreviation of nothing is an error that is expected. F# rejects the project for any other error, and then it isn't compared.

## How I know that the comparison works

- It found most of the mistakes in the model while I wrote it: each came as the smallest project that differs.
- In its first form it skipped a name as soon as anything older was unknown, and so hid a fault. Now what is known has to be the newest part of F#'s list.
- Of 25 faults that I put into an earlier state of the model, 21 made projects differ. Two needed the small programs of the branch below, one overflowed the stack, and one changed nothing.

## Checks

On this commit alone: `cargo fmt --check`, clippy for sema and oracle-harness with `-D warnings`, strict docs for sema, and all `name_env` and `name_tables` tests pass. The generator has its row in `boundaries.tsv`, and the harness's `hostile` tests pass.

I didn't run the rest of the sema suite again for this branch: it only adds tests.
