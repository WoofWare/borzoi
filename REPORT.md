# #2104: a union's private cases (restart)

Branch `claude/private-cases-only-withhold-2104`, commit `aed5d626c383d0f102d5d9b4e6726c69c95c57c2`, on `main` at `6688e4816`.

It restarts `claude/parked-private-cases-2104`, which took four review rounds. The design is the one from the verdict.

## What it does

`type Token = private | Some of int` in a library brings `Some` into scope when it's opened, though a program that uses it gets
an error. We didn't know of such cases, and went on answering that `Some` is FSharp.Core's.

- **The reader** has a new field, `Entity::private_case_names`. `union_cases` is as on `main`.
- **Resolving a file is as on `main`.** When it's done, each bare name, head of a dotted path read as a value, or head of a
  pattern loses its answer if that answer was in scope before an `open` which brought in a private case of the name.
- **What counts as "before"** is the place that the walk already knows for each entry: the `open` that brought it in, or its
  own declaration. So I keep only the last such `open` for each name, and need no rule for what a later `open` undoes.

## How I know

- **It can only take answers away, and every test checks that.** Each file that sema's tests or the gate resolve, and that
  meets a private case, is resolved a second time without them. Every field of the two results has to be equal, but for
  answers that became `Deferred`. It works like `surface-reference` and is on with it. With the old design put back in one
  place, it fails at once.
- **`private_case_withdrawal`** (new): two libraries with random declarations under three names, in both orders, and 120 random
  programs. 648 answers and 171 inferred types or members go away, and nothing else changes.
- **`private_case_open_grid`:** 2,810 uses, each compared with F#, 0 wrong. It has five new dimensions: a value of the same
  module, a value or a case of the program after the `open`, a library's case opened after, and a file in the union's own
  namespace.
- **Each part undone fails a test:** expressions (120 wrong), bare heads of patterns (31), applied ones (31), `open type` (20),
  other `open`s (162), "before" itself (123 answers lost) and a value of the same `open` (18 lost).

## What it costs

**No answer in the gate's projects:** 26,729, as on `main`, and 0 differ from F#. The sweeps over F#'s own source didn't move
either.

One line of an older manifest did (`assembly_container_precedence_grid`, `S54`): a namespace with a private case and then a class
of its name. F# means the class, and we had that right only because we didn't know of the case. The verdict expected it.

Answers can be lost where something else of the name comes from the same `open`, or from another DLL at the same path, and we
can't say which comes last.

## What stays wrong

- The names in a pattern under a private case's head, where an earlier active pattern with parameters has the name. F#
  rejects those programs, and `main` does the same. The commit says so.
- Where a *public* case shares its name with another library's active pattern, as before. It's in the issue that you filed.

## Compared with the parked branch

`case_beside_pattern_grid`, the `Private` and `Hidden` variants and all rules about arguments are gone. The product's code is
about 170 lines, most of them comments, plus 130 for the check. Variables under a private case keep their answers, which the
parked version took away.

**The comparison of the reader with F# isn't here.** It needs the pairing that #2292 brings. A wrong name in the new field could
only cost answers, and the grid covers how the reader tells private, internal, public and hidden cases apart. I can add the comparison as a small change once #2292 has
landed.

No subagent: the second walk checks on every file what one would look for.

## Checks

On the final commit: formatting, Clippy for the workspace, Clippy without features for cst, assembly, msbuild and sema, strict
rustdoc, and the 10 sema tests closest to the change: all pass. On the commit before, which differs in a struct that Clippy
asked for and in that manifest line:

- `borzoi-assembly` and `borzoi-oracle-harness`: 1,412 passed. `borzoi-sema`: the library's 377 tests, and 1,147 others that I
  selected by name (cases, patterns, opens, libraries, literals, incremental reuse). One failed, for that manifest line.
- The sweeps `resolve-corpus`, `silent-region`, `infer-corpus-diff`, `infer-corpus-dump`, `attr-resolution` and
  `infer-incremental`, and the gate's `resolution` step: all pass, and no manifest moved. Each ran the second walk.

Left to CI: the rest of the sema suite and its other sweeps, the LSP's tests, `borzoi-corpus-diff`, and the rest of the gate.
