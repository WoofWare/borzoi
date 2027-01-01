# #2104: a union's private cases (restart)

Branch `claude/private-cases-only-withhold-2104`, commit `e1f712fb07eba2bea2077afd83688d8f9a74b87f`, on `main` at `870379e66`.

**Parked after review round 5 of the restart.** Every name that it puts right is in a program that F# rejects (FS1093), and no
project of the gate has such a case. The work is done but for two findings, which I haven't looked into or fixed:

1. **Answers lost for nothing** (`crates/sema/src/assembly_env.rs:3485`). If another DLL declares something in
   `Microsoft.FSharp.Collections`, that namespace comes in once more, without saying which library it's for. Then a private `Some`
   there takes every `Some` away. It only loses answers.
2. **A test that is too weak** (`crates/sema/tests/all/private_case_withdrawal.rs:398`). On the path that the product uses, it
   counts the differences and doesn't look at each.

**To run the two grids,** and the random programs and the exception for conversions with them:

```sh
nix develop --command cargo test -p borzoi-sema --test all private_case
```

They're `an_open_brings_in_private_cases` (`private_case_open_grid.txt`) and `a_private_case_counts_wherever_it_is_open`
(`private_case_places_grid.txt`). After an intended change, `BORZOI_UPDATE_MANIFESTS=1` in front writes the manifests anew.

It restarts `claude/parked-private-cases-2104`, which took four review rounds. The design is the one from the verdict.

## What it does

`type Token = private | Some of int` in a library brings `Some` into scope when it's opened, though a program that uses it gets
an error. We didn't know of such cases, and went on answering that `Some` is FSharp.Core's.

- **The reader** has a new field, `Entity::private_case_names`. `union_cases` is as on `main`.
- **Resolving a file is as on `main`.** When it's done, each bare name, head of a dotted path read as a value, or head of a
  pattern loses its answer if a private case of that name was open where it's used. Which came last isn't asked.
- **"Open" means** by an `open` or `open type`, as the file's own namespace, or by a library itself. In the last case, only that
  library's own part of the namespace counts.

## What it costs

**Nothing in real code.** No answer in the gate's projects goes (26,729, as on `main`, and 0 differ from F#), and no manifest of
the sweeps over F#'s own source moved.

- **In the grid: 243 of 1,500 right answers,** compared with the version that had numbered steps. They are uses where something
  else of the name is opened or declared after the private case. `private_case_open_grid.txt` lists them.
- **In the 82 packages with DLLs that I have here:** three have private cases that an `open` brings in, 17 in all. FsCheck has
  `Config`, `Gen` and `Property`, FSharp.Compiler.Service `FSharpUnresolvedReferencesSet` and `ILArrayShape`, and Fantomas.FCS
  `ILArrayShape` as the name of something public too. None shares a name with FSharp.Core. I don't know which 191 packages you
  mean.
- **FsCheck:** I tried ten usual lines of its API, as `Gen.map`, `Config.Quick` and `gen { … }`. None lost an answer, as `Gen` in
  `Gen.map` is read as the module.
- **In #2544's grid** (`own_module_contest_grid`) six lines went. They had 3 wrong answers of `main`'s, pinned there as #2104, and
  11 right ones where a library's value or case comes after the private one.
- One line of an older manifest went (`assembly_container_precedence_grid`, `S54`): a namespace with a private case and then a
  class of its name.

## How I know

- **It can only take answers away, and every test checks that.** Each file that sema's tests or the gate resolve, and that
  meets a private case, is resolved a second time without them. Every field of the two results has to be equal, but for
  answers that became `Deferred`.
- **`private_case_open_grid`** (new) has 3,826 uses, each compared with F#, 0 wrong: what the library says about the cases, six
  ways to open them, and 15 kinds of other things with the name, before and after.
- **`private_case_places_grid`** (new) has 900 uses, 0 wrong: the private case in each of five namespaces that a program can have
  open, and something else of the name in each of them too.
- **`places_of_answers`** has a class, `open Extra` with a record `Widget<'T>`, and two libraries with the same namespace.
- **`private_case_withdrawal`**: 120 random programs over two random libraries. 1,263 answers and 211 inferred types or members
  go away, and nothing else changes but for conversions (round 4).
- **Each part undone fails a test:** expressions (161 wrong), bare heads of patterns (40), `open type` (42), modules (44),
  namespaces (2), what a library opens itself (1), and only that library's part of it (an answer lost).

## The review rounds

**Rounds 1 to 3 each found a question of order.** The version without any order has none left. It has about 70 lines less than
the one with numbered steps, and the change to the product is 216 added lines with their comments, plus 100 for the
second walk.

- **Round 4:** 1, the 14 paths of the metrics: in the manifest now. All tests called `the_metric_namespace_is_pinned` pass.
  2, conversions: right, and I left the rule as it is. `int x` has no type if that of `x` is known and not one that `int` takes,
  and has the type `int` if it isn't known. So with `Error` withdrawn, `int (Error d)` is an `int`. F# gives it that type in every
  program that it accepts. Looking at the operand's head wouldn't have been enough: `let it = Error d in int it` does the same.
  - **I looked for other such places, and there are none.** One run had 14,136 uses: 744 forms (every operator and conversion
    with rules of its own, and many other expressions) over 19 kinds of things withdrawn. All 264 expressions with a type that they
    didn't have were such conversions, or contained one.
  - **The exception is pinned exactly.** With each conversion typed by its target on both sides, a switch for tests only, nothing
    may differ. `what_inference_makes_of_a_withdrawn_name` holds that for a smaller table in the normal suite, and the random
    programs have two conversions too.
- **Round 3:** 1, the record `Widget<'T>`: no longer matters. 2, another library's part of a namespace: right, fixed. 3,
  `completeness_failures`: right, asserted.
- **Round 2:** an `open` that finds two things, and a library's own `open` against the file's namespace: no longer matter. The
  namespace that the walk leaves out counts.
- **Round 1:** libraries that open themselves are covered. Internal unions that a friend sees are left to #2502.

## A bug of `main` that turned up

It's about a public case, so I left it alone. I know of no issue for it. `open Shared` finds a project module as written, and
then the walk leaves out every namespace that only the libraries have:

```fsharp
namespace Near.Shared                          // a library
type Token = Ping of int
```
```fsharp
module Shared                                  // Shared.fs
let Ping (x: int) = x
```
```fsharp
namespace Own                                  // App.fs
module App =
    open Near
    open Shared
    let used = Ping 1                          // F#: Token.Ping. We say Shared.Ping.
```

It also happens without `open Near`, in a file of `namespace Own`, where the library has `Own.Shared`.

## What stays wrong

- The names in a pattern under a private case's head, where an earlier active pattern with parameters has the name. F#
  rejects those programs, and `main` does the same. The commit says so.
- `Property.ofTestable true` with FsCheck. F# finds the private case `Property` and rejects it, and we say it's the module, as
  `main` does. Withholding that would take `Gen.…` and `Config.…` as well, which are right.
- Where a *public* case shares its name with another library's active pattern, as before. It's in the issue that you filed.

## Not here

**The comparison of the reader with F# isn't here.** #2292 has landed since, and its lists of lines could take it as a small
change. A wrong name in the new field could only cost answers, and the grid covers how the reader tells private, internal,
public and hidden cases apart.

## Checks

On the final commit, before its last rebase if `main` has moved, all pass: formatting, Clippy for the workspace, Clippy without
features for cst, assembly, msbuild and sema, strict rustdoc, the library tests of `borzoi-corpus-diff`, and the sema tests around
this change, built-in operators and the metrics.

Before round 4: all tests of `borzoi-oracle-harness`, and both of #2544's grids, the contest grid with its six lines gone.

On the same change just before #2544 landed, and all pass:

- Formatting, Clippy for the workspace, Clippy without features for cst, assembly, msbuild and sema, and strict rustdoc.
- All tests of `borzoi-assembly` and `borzoi-oracle-harness`. `borzoi-sema`: the library's 377 tests, and 1,029 others that I
  selected by name (cases, patterns, opens, libraries).
- The sweeps `resolve-corpus`, `infer-corpus-dump` and `infer-incremental`.

On the same product code, before the tests were finished: the sweeps `silent-region`, `infer-corpus-diff` and `attr-resolution`,
and the gate's `resolution` step.

Left to CI: the rest of the sema suite and its other sweeps, the LSP's tests, `borzoi-corpus-diff`, and the rest of the gate.
