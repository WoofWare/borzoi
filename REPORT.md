# The first of a `let rec` group's cases counts (#2601)

**Commit:** 50bdcb035 on `claude/first-active-pattern-of-a-rec-group`, one commit on `main` at d6fdcd59b.

It fixes #2601. In a `let rec … and …` group where two active patterns have a case of one name, we now
name the first binding's, as F# does. The right answer was a few lines away, so nothing had to be declined.

## What was wrong

F# adds the group to the scope from the last binding back to the first (`AddLocalVals`,
CheckExpressions.fs). We added it forwards. The bug was wider than the issue says: it also hit groups in
functions and among a class's `let`s, and uses in the bodies of the group itself.

An `open` of the module and a path through it read the finished module, where the last one counts.
We had those right, and they haven't changed.

## What it costs

Nothing that I could find. A new grid (`let_group_case_grid`) asks F# about 448 uses: 12 kinds of group,
with and without `rec`, in a module, a function, a class and its statics, from up to ten places.

| On `main` | Now | Uses |
|---|---|---|
| wrong | right | 136 |
| wrong | declined | 8 |
| declined | right | 34 |
| right | right | 132 |
| declined | declined | 138 |
| right | wrong or declined | 0 |

The 34 come from a second, small change. A function with parameters and an attribute used to count as a
possible `[<Literal>]`, which kept a case of its name from being answered. My first version lost answers
because of that (the tester found it), so now it doesn't count.

## What it doesn't claim

Three faults nearby were there before, and still are. Each is in programs that F# accepts, and I found no
issue for the first one:

1. **The parameters of a group's bindings don't see the group's own cases.** In the program below, the `Z`
   in `h`'s parameter is the inner pattern's, and we name an outer one. This change alters *which* outer
   one. So two uses of `k` in this program, which `main` has right by luck, are now declined and wrong:

   ```fsharp
   module First
   let k = 1
   let rec (|Z|_|) (k: int) (q: int) = if q = k then Some q else None
   and (|Z|X|) (q: int) = if q = 0 then Z q else X
   let f () =
       let rec (|Z|_|) (q: int) = if q = 0 then Some q else None
       and h (Z k) = k
       0
   ```
2. **A `module rec`.** F# takes all of its `let`s for one group, so the first declaration in the module
   counts. We were wrong there before, and still are, sometimes with another wrong answer. This belongs to #2147.
3. **A literal last in a module's group.** We decline; F# takes the first case.

## How I know

- **Undone in parts**, on the commit as pushed: without the module half, the local half, the class half or
  the attribute part, the grid fails each time. Dropping the "only if `rec`" condition isn't noticed, and
  can't be: without `rec`, a group has one binding.
- **A fresh tester**, who had the code and the issue but not my reasoning, ran about 100 programs by hand
  and 1,650 random ones against F#. They found the lost answers, a false comment and a weak check in the
  grid, all fixed. Points 1 and 2 above are theirs as well. The fix itself held everywhere.
- **The random projects of the next branch** give 53 more wrong answers without this fix.

## Checks

On the commit as pushed:

- `cargo fmt --check`, workspace clippy, featureless clippy for `borzoi-sema`, strict rustdoc for it: pass.
- `borzoi-sema`'s tests: 1,974 + 382 + 4 passed, none failed.
- The harness's `hostile` tests: 90 passed. The grid needed a row in `boundaries.tsv`, and has one.

`main` has gained one commit since (#2604). This change merges with it cleanly; I haven't rerun the tests on
the merge.

`corpus-sweeps.sh sema` passed in full, and no manifest moved. That was before the rebase onto `main` at
d6fdcd59b, with the same change to the resolver.

Left to CI: the other crates' tests (`lsp` above all), the other sweeps, and the whole-project gate.

## Worth an issue

Point 1. Its program is small, F# accepts it, and we answer with the wrong declaration.
