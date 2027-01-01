# Report: `| null` in an `extern`

Branch `claude/parser-shapes-from-real-code-extern-null`: one commit, **`897f7b7`**, on `origin/main` at `0b2463e`. It replaces `619ae5f`.

**What it claims:** after a C type, `| null` is read wherever F#'s grammar has it, and is reported below F# 9. An `&` that F# takes for a prefix operator is an error.

**What it doesn't:** reading on after a broken prototype isn't improved.

## What changed after Codex round 3

This is the narrower version that the independent reviewer asked for.

**Deleted:**
- everything that skipped tokens to find a name or the next argument, and with it the causes of findings 1 and 2;
- the accessor `nulls()` and all that came from it: the locks, `preview.rs`, `matrix.rs`, `accessor_coverage.txt`, the feature `extern-nulls` and the edits to `tools/cst-grid-base.sh`;
- the grid of stray tokens with its two manifests.

**Kept:** the `| null` itself, the error for the `&` (reported, and then taken as on `main`), and the F# 9 gate. `void | null` is now as on `main`.

**Finding 3:** the tests' reader takes the suffixes in source order from the node's own tokens, and asserts that all but `null` equal `c_type_suffixes()`, in order. Nothing is sorted.

## How I know

- **The grid,** where F# decides each cell, and its tree is compared where it accepts: 6 bases, every run of up to two of 11 suffixes, seven named runs of three, and 11 layouts (line breaks and comments inside the type), in 11 places. All 9,361 cells agree; 1,575 of them fail over `main`'s parser. It has no manifest.
- **`string | null` must be taken** in each of the eight places where F# takes it. It's a list, so the test can't pass by rejecting everything.
- **The `&`:** `extern int &f(int x)`, `extern int f(int &x, int y)` and `extern int f(string | null &x)` have one error, on the `&`, with the right name and arguments, and `let after` is kept.
- **Round 3's three files** are pinned to what `main` does; I ran that test over `main`'s parser too. In one of them `main` loses something: `extern int f(int x`, without its `)`, takes the `open System` below it.
- **F# 8 and 9:** the error below 9, and none in 9.

## Checks

On this very commit, all passed in the end: `cargo fmt --check`; Clippy on `borzoi-cst` and the harness with all features, and on `borzoi-cst`'s library alone; its docs with warnings as errors; every grid of `borzoi-cst`; the harness's `hostile::` tests; and the sweeps `recovery` and `parser-corpus-diff`.

The machine ran out of memory in both sweeps, once in `recovery` and twice in `parser-corpus-diff`, which were killed. `recovery` passed when I ran it again. Of `parser-corpus-diff` I ran the four tests one at a time, and not all at once as its script does, and all passed. No manifest moves.

**Not run on this version:** the full `borzoi-cst` suite; it last ran on `4f964eb`, two versions ago. **Left to CI:** that, the other sweeps, `borzoi-sema`, `borzoi` and the whole-project gate.

## An issue to file

The brief says not to open issues, so please file this one.

> **cst: one wrong token in an `extern` turns the rest of it into another declaration**
>
> `extern int int f(int x)` is an error, rightly, but we give the prototype up at the second `int`, and `f(int x)` becomes an expression of its own. The next declaration is mostly kept.
>
> To measure it, each of 90 tokens was put into each of 16 places of a prototype. In 268 of those cells, part of the prototype becomes a second declaration. Some of them:
>
> - `extern int 1 f(int x)`
> - `extern int private ? f(int x)`
> - `extern int() f(int x)`
> - `extern void open f()`
> - `extern int f([<A>] int ; x)`
>
> F# keeps nothing of such a prototype, nor of what is below it, so it can't say what the right answer is. The rule to aim for is that one prototype stays one declaration, and that no declaration is lost that we keep today.
>
> A first attempt skipped tokens until it found the name or the next argument. It got the 268 down to 23, but:
>
> - `extern int f; extern int g()` became one declaration, named `g`;
> - `extern int f(int x;;` lost the `let` on the next line;
> - many unfinished prototypes in a row took quadratic time.
>
> So a fix has to stop at `;`, `;;` and the end of the prototype's own block, and to bound how far it looks. `a_broken_prototype_leaves_what_follows_it` pins the first two files.
>
> **Done when** a grid of stray tokens holds both rules.

The code of that grid is in the old version of this branch, `619ae5f`: `a_prototype_with_a_stray_token_is_one_declaration`, with `extern_strays.base.txt` for `main`. The branch no longer holds that commit after this push, so copy it if you want to keep it.

## PR text

`extern int f(byte[] | null value)` is valid since F# 9, and we reported an error. F# takes `| null` after any type of an `extern`, in the arguments and the return type, and before or after the `*`, `&` and `[]` that may follow it. We now do too, and report it as a missing feature below F# 9.

`c_type_suffixes()` leaves the `| null` out, so the typed syntax tree shows such a type without it.

An `&` that touches only the name after it (`int &x`) is now an error, as in F#. We still read it as the type's, so the name and the arguments stay.

Reading on after a prototype that is broken otherwise is as before. So `extern int | null int f(int x)` leaves `f(int x)` as an expression, as `extern int int f(int x)` does on `main`.

Tested against F# with a grid of types, suffixes, spaces, line breaks and comments, in every place where a prototype has a type.
