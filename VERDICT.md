# Design review of 2275

**Verdict.** The sixth finding is real. It is narrow, it isn't the only file of its kind, and every file of that kind that I found has one cause. The main idea is sound: a raw `let` right after the layout end of a module-level `let` is the next definition. What goes wrong is the second idea in the same commit: a relabelled keyword (`do`, `do!`, `fun`, `function`) in that place is the first `let`'s body. That one admits a virtual `let` by accident, which is the sixth finding. It also caused the fourth round's parser finding, and it brings a dependency on the `do` branch. **I recommend parking this branch and landing only the `let` half.** I prototyped that half. In 573,465 generated files it rejects no valid file that the base accepts and loses no tree that the base gets right. It keeps 1,064 of the 1,102 manifest lines that the commit removes, and adds none (the commit adds 21).

**How I checked.** I built the base's rule, the commit's rule and several narrower rules into one test binary and graded each against F#'s parser through `tools/fcs-dump`. For each file I compared the verdict, the tree if F# accepts it, and the declarations kept if it doesn't. The "base" here is the commit's parser with its changes switched off. The files are:

- every sequence of up to three lines from 18 line kinds, and every sequence of four lines from 7 kinds, at columns 0, 2 and 4
- shorter sequences in `begin … end` and in `module M =`
- three-line sequences with continuations such as `: unit`, `then g ()`, `, 2`, `in y`
- 120,000 random files of 4 to 7 body lines

| against the base | the commit | the narrower rule |
|---|---|---|
| valid files newly read right | 3,054 | 1,725 |
| valid files that lose a right tree | 0 | 0 |
| **valid files newly rejected** | **11** | **0** |
| valid files newly accepted with a wrong tree | 0 | 0 |
| invalid files no longer accepted | 967 | 966 |
| invalid files newly accepted | 52 | 52 (see question 3) |
| broken files that lose a declaration | 263 | 64 |
| broken files that get one back | 14,510 | 8,522 |

F# accepts 78,458 of the files.

## 1. Is the sixth finding real?

Yes, all three parts, with one correction:

```fsharp
let w = 1 in
    [<A>]
    let x = 1
  let y = 2
```

- F# accepts it, as three declarations.
- The base reports no error, **but its tree is wrong**: it detaches `[<A>]` from `x`. So the author's sentence "no valid file that `main` reads right is read wrong" still holds. What is new is a false error on valid code.
- The commit rejects it: ``expected expression after `let` binding``.

**There are more.** I found 11 such files: ten of the 194,481 four-line files, and one random file in a `begin … end` module. All have the same shape: `let … in`, then `[<A>]` on a deeper line of its own, then two `let`s with no separator between them. The columns vary, and the last `let` may end in `in`. The base gives a wrong tree for all 11. I found no other kind of valid file that the commit reads worse.

**The cause** is `unseparated_let_body_starts_at` (`crates/cst/src/parser/expr_atom.rs:1270`). It excludes a raw `let`, then admits every virtual that isn't layout. `Virtual::Let` is one of those.

In F#'s grammar the answer depends on the parser's state. After `let … in` with no separator, only `moduleDefns` can follow. There, `hardwhiteLetBindings` can only end as a definition (`pars.fsy`, `moduleDefnsOrExpr` and `moduleDefns`). Where an expression is allowed, it could also go on as a `let` expression.

## 2. What do the six rounds have in common?

| round | finding | kind |
|---|---|---|
| 1 | `let y = 2 in` accepted | a definition-only place, read as one that allows an expression |
| 1, 3, 4 | the tests could hide a failure | test quality |
| 2 | malformed `#if` line accepted | an older mistake, uncovered |
| 2 | the motivating file wasn't in the test | test quality |
| 4 | `do f()⏎ : unit` accepted | **relabelled keyword as a body** |
| 5 | `open System; let x = 1⏎ let y = 2⏎let z = 3` accepted | an older mistake, uncovered |
| 6 | the file above rejected | **relabelled keyword as a body**, in a definition-only place |

Three things recur:

- **The parser guesses grammar state from neighbouring tokens.** F# decides by whether a separator has come since the last declaration. The declaration loop doesn't keep that fact: a layout `DeclEnd` clears `needs_sep` just as a separator does. So the commit rebuilds it from the token before the `let` (`definition_only`, line 1098) and the token after the binding (line 1270). Rounds 1 and 6 are both places where a neighbour isn't enough.
- **One commit makes two claims.** "A `let` is never the body" and "a relabelled keyword is the body" have different risks. The second accounts for the parser findings of rounds 4 and 6.
- **The base rejects some invalid files only by luck.** Any fix here uncovers older mistakes (rounds 2 and 5). That isn't a fault of the approach, but the claim has to say so, or each review will find another.

So the approach isn't wrong for `let`. It is too weak for the second claim.

## 3. The smallest claim worth landing

> A `let` or `use` that follows the layout end of a module-level `let`, with no separator between them, is never that `let`'s body: it is the next definition, and no `in` can end it. What we do with anything else in that place doesn't change.

**Code that stays**

- The exclusion of a raw `let` or `use` where `layout_body_idx` is computed (line 1157). The base's condition that the follower is a raw token stays too, so a virtual `let` can't be a body.
- `definition_only` and its use (lines 1098 and 1140). Without it, 42 more invalid files are newly accepted, such as the one in round 1.
- In `module_let_is_inline_in_expr` (line 1385), one new case: after a layout end, a raw `let`, a raw `use` or a virtual `let` means "not an expression". Everything else there keeps the base's rule. Without this case, valid files such as `  [<A>]⏎  let x = 1⏎let y = 2` go from rejected to accepted with a wrong tree.

**Code that goes**

- The admission of relabelled keywords, and with it the `clean` parameter and the import of `is_layout_virtual`.
- The stacking on the `do` branch. This rule never reads a `do` as a body. I tested on top of that branch, not directly on `main`, so this needs one confirming run.

**Tests**

- Keep `no_in_ends_a_let_after_an_unseparated_one`, `attributes_stay_on_a_let_before_an_unseparated_one`, `a_definition_is_no_body_of_a_broken_let` and `a_last_let_hides_no_mistake`. All four pass with the prototype.
- Keep `what_follows_a_let_with_no_separator`, but pin `do ()`, `do! y`, `fun a -> b` and `function _ -> b` as `OtherTree`. With the prototype, exactly those four followers differ from its table (96 files).
- Delete the list of 21 accepted regressions in `parser_diff_recovery.rs`. They don't happen with the narrower rule, and the test reports the list as stale.
- Of the manifests that the commit changes, only `debris_grid` (12 lines) and `module_recover_grid` (19 lines) hold noticeably more than they do now. `composed_pairs` holds 4 more and `random_edits_recovery` 3 more. The manifests' checks against the base pass.

**What it gives up**

- Valid files such as `  let x = 1⏎do ()` keep the wrong tree that they have on the base: 1,329 of the generated files. None gets worse. This should become an issue of its own.
- Some of the recovery in broken files: 8,522 improved files instead of 14,510.

**What it still can't claim.** 52 invalid files are newly accepted, the same number as with the commit. For each, I found one line whose removal leaves a file that F# still rejects and the base already accepts. So each hides an older mistake, as in round 5. The pull request should say that from the start, and should link an issue for the `let` that isn't first on its line.

**Holding it to F#.** Use the closed domain in question 4. The assertions are: if F# accepts a file, we give the same tree or the file is pinned. If F# rejects it, we reject it or it is pinned. No pinned line may be new compared with `main`.

**Is it worth landing?** Yes, mainly for half-typed code. The manifest lines are declarations that we lose today when a broken `let` comes before another one. The valid layout itself is rare: the author's report says that none of 6,761 real files changes. I didn't repeat that count.

**A one-line repair exists, but I don't recommend it alone.** Excluding `Virtual::Let` in `unseparated_let_body_starts_at` fixes the ten four-line files and changes nothing else in the 379,377 files where I tried it. It keeps the second claim, the 21 lost declarations and the dependency on the `do` branch.

**A different design, separately.** The full answer is for the declaration loop to remember whether a separator has come since the last declaration, and to ask that instead of looking at neighbouring tokens. I prototyped a small version in the same 379,377 files. It had no valid file worse than the base, and it lost fewer declarations than the commit in broken files. It's the right home for the `do`/`fun` half, and for the valid files that we still reject (#2124). It is a wider change to the loop, so it shouldn't be added to this one.

## 4. What would have found it earlier?

**Every sequence of four short lines, at every column.** The commit's tests vary what follows one `let`, with a few hand-picked lines before it. The defect needs four lines: something that leaves only a definition possible, an attribute on its own line, a `let`, and another `let`. My exhaustive three-line table, with 18 kinds of line, doesn't contain it. The existing `decl_sequence_grid` has only pairs.

A small closed domain is enough: `let x = 1`, `let x = 1 in` and `[<A>]`, each at column 0, 2 or 4, in all sequences of four. That is **6,561 files, and it contains all ten four-line failures**. F# accepts 1,010 of them. Adding `do ()` makes 20,736 files and covers the other claim. The full run with seven kinds (194,481 files) took about two minutes in a debug build with several parser variants, so it could be an ignored sweep.

It should use the mechanism of `decl_sequence_grid`: a manifest of files that differ, plus the base file that says what `main` does. **It must also compare against `main` by verdict.** The base's tree is already wrong for these files, so a check that only asks "did a right tree become wrong?" passes. The author's tables asked nearly that question.

**Also seen, not caused by this change:** `let x = 1⏎  [<A>]⏎exception E` panics in a debug build, on the base as well (`bump_into stamped EXCEPTION_TOK onto the layout virtual DeclEnd`, from `crates/cst/src/parser/decls_repr.rs:728`). F# rejects the file. The check behind the panic has tests only for debug builds, and I didn't try a release build. It deserves its own issue.

**Not checked:** the corpus sweeps other than `recovery`, the whole-project gate, and the `sema` and `lsp` suites with the narrower rule.
