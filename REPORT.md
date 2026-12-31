# Object expressions with more than one interface: #2019, #1858 and #1862

One rule fixes all three issues, so there is one branch and one report. I never made
`claude/interface-after-binding-1858` or `claude/second-interface-1862`.

**Commit:** `9be10f8` on `claude/interface-right-of-new-2019`, one commit on top of `main` at `d722e38`.

**It's ready for the next review.** The four findings of the first round are fixed, and the checks you asked for pass.

## What was wrong

F#'s `objExpr` rule in `pars.fsy` names the layout tokens that may stand between the parts of an object expression. Our
parser guessed at them, and each issue is a place where it guessed wrong:

- **#2019:** an `interface` further right than the `new` leaves a second block-end token, which we didn't take.
- **#1858:** after `with X = 1`, the binding's own block has to end before the `with` does. We didn't end it.
- **#1862:** when members are no further right than their `interface`, F# opens no block for them, and our
  member loop took the next `interface` for a member.

The parser now takes those tokens where the grammar names them, and reports any others.

## The review's four findings

1. **The `and` after an inner `}`:** fixed. The binding loop now also looks at the source, where the `}` still stands. I said
   earlier that the property loop (`get … and set …`) had the same mistake. That was wrong: `main` reads those texts as F# does.
2. **`{ new T() + 1 interface I … }`:** fixed. Interfaces are read only straight after a constructor call.
3. **The grid's comparison with `main`:** it's now in `tools/cst-grid-base.sh`, with a base file of 2,411 entries, and uses
   `check_no_worse_than_base`. **There is one accepted loss, and it needs an issue number, which I may not open:** with
   `interface I)` as the last line inside the braces, `main` keeps `v` and turns `let after = 1` into error tokens. We keep both, but
   `after` ends up inside `v`. The script now takes `crates/cst/src/syntax` from the checkout, because the grid uses an accessor
   that `main` lacks.
4. **The grid's `+` marker:** it's now `↳`, so it can't be confused with source text.

The grid also has the new cases: nested objects with `and` after the inner `}`, and 37 heads that aren't a plain constructor call.
While adding them I found that a property with nothing after its `and`, or in an object expression after its `with`, was
accepted. F# rejects it, and now we do.

**The commit you reviewed, `d3ec75e`, had a failing test.** I had pinned a count of 116 where it should have been 39, and handed
it over before the `cst` tests had finished. It's fixed.

## What it claims

- For every layout I tried that F# accepts, we accept it and give the same tree.
- `interface I with X = 1` now has its bindings in the tree, as `InterfaceImpl::bindings`. We never read them before.
- We now reject an `interface` inside a `with` block that is still open, members that an object expression can't have, such as
  `let`, and a base that is more than a constructor call.

## What it doesn't claim

- For texts that F# rejects, we sometimes get other layout tokens, or lose a declaration that F# keeps.
  `obj_expr_interface_grid.txt` lists 165 of these: 71 other tokens, 36 where the layout warning FS0058 differs, 54 lost
  declarations, and 4 that we accept. The 4 are `{ x⏎ with }`, which `main` accepts too.
- Sema records nothing inside an interface's value bindings, as it already did for the base type's.
- The published facades (v4.6 to v11) don't offer the new accessor. Adding it would change their wire schemas.

## How I know

Everything was compared with F# (`fcs-dump`): the verdict and the tree. "Wrong" is a wrong verdict or a wrong tree.

| Texts | `main`: wrong | Now |
| --- | --- | --- |
| 101,252 layouts, with nested objects and odd heads | 16,919 | 0 |
| 21,793 odd texts: every language version, separators, comments, CRLF, `#if`, odd members | 4,699 | 0 |
| 28,075 layouts that F# rejects | 1,891 | 0 |
| 80,000 random programs | 1,510 | 42 |

The "Now" column ran on `f2f407b`, which is this commit but for one comment line in the base file. The `main` column ran on `6aaa6c4`,
three commits back; the only parser change since is `(mod)` as an operator name. The tools were throwaway ones.

- **The 42** are texts that F# rejects and we accept. `main` accepts 32 of them too, and rejects the other 10 for another reason.
  Nearly all are `do { …⏎ } |> f` with the `}` left of the block, an older flaw.
- **Broken code, random programs:** 1,303 come closer to F# than on `main` (742 that we no longer accept, 561 that lose fewer
  declarations), and 435 move away: the 10 above, and 425 that lose more declarations. Of the 425, 356 leave less of the text as error
  tokens than `main` does, 25 the same and 44 more. I told you 2,038 earlier; that was wrong.
- **Why some lose more:** `main` gave up on the object at once. We read it, then reach the general recovery, which can take the next
  declaration into an unclosed block. `main` does the same with a type's member in an unclosed bracket.
- **Broken code, layouts:** 16 of the 101,252, all one shape, also lose a declaration that `main` keeps:
  `{ new U() interface L with X = { new T() with⏎ member _.M = 1 interface I with⏎ X = 1 } and Y = 1 }`.
- **The clearest loss** is an unfinished `let` in a value binding with no `}`:
  `let v =⏎    { new T() with        X =⏎           let a =⏎let after = 1`.
- **Undoing each part:** I switched off 19 parts one at a time, and each makes a test fail. The property-loop change broke nothing,
  so I took it out. All of this was on earlier versions, before the rebase onto #2488.

**The rebase onto #2488** needed a fix of its own. #2488 stops code from counting the parser's errors, and mine did, so it now uses
`error_mark` and `errors_added_since`. The figures above are the same before and after.

**A regression found on the way, now fixed.** On an earlier version, `c63ccf4`, a stray `}` after an item in a type (`let a = 1 }`)
put the next declaration in the wrong module. The `recovery` sweep found it; my own texts and the subagent's didn't.
`recover_stray_brace_after_a_type_member` now covers it.

## Manifest lines that moved

- `parser_corpus_diff.txt`: `seqcore.fs` has #2019's layout and loses its false errors. In `Object - Class 06` to `09` the
  unfinished last member no longer reads past the `}`; 08 and 09 now match F# exactly.
- `composed_programs.txt`: 11 lines gone and none new. We wrongly accepted 9 of those texts, and misplaced two declarations of a tenth.
- `infer_corpus_dump.txt` (sema): `seqcore.fs` only. We now read `let mutable shouldDisposeOriginalAtTheEnd = true`, as `bool`.
- `accessor_coverage.txt`: one line for the new accessor. `obj_expr_interface_grid.txt` and its base file are new.

Two tests that pinned our old leniency now check that we reject the text, as F# does.

## What the subagent tried and found

It ran about 590,000 texts on an earlier version, over every language version and without my conclusions. It found two gaps, both
already on `main` and both fixed: an enclosing `do` after the brace (`while { … } do z`), and `end end`. It reported no text that
`main` got right and we got wrong, but it missed the stray `}` and the review's first two findings.

I re-ran the 6,257 texts it had flagged, before the last fix. 403 wrong rejections are now right, and 360 wrong acceptances are now
rejected. 725 broken ones lose more declarations than on `main`; 313 of those also have more error text. 410 that both of us used to
reject are now accepted by us alone, because of older flaws that `main` hid by failing earlier.

## Checks

| Check | On | Result |
| --- | --- | --- |
| fmt, workspace Clippy, featureless Clippy and strict docs for `cst` and `sema`, facade locks | `f2f407b` | pass |
| Full `borzoi-cst` tests | `f2f407b` | pass |
| All `cst` and `print` sweeps, `infer-corpus-dump` | `f2f407b` | pass |
| The object-expression and recovery tests | `9be10f8` | pass |
| Full tests: `print`, `print-wire`, `syntax-wire`, `astgen`, `oracle-harness`, `sema`, `borzoi` (server), `corpus-diff` | `c63ccf4` | pass |
| The other `sema` sweeps; server sweeps `lsp-parser-corpus`, `path-equal-buffers`, `xml-doc-shipped`, `xml-doc-source` | `c63ccf4` | pass |

**Left to CI:** the last two rows on the final commit, the server's `inheritdoc` sweep and those after it, and the whole-project gate,
which I never ran.

**Not checked:** where our errors are placed compared with F#'s, `.fsi` files (an object expression can't stand in one), and the
msbuild and nuget sweeps. No codex review, as the rules say.

## Follow-ups worth an issue

`main` gives the same answer on all of these, apart from the first line.

- **Needs numbers:** the accepted loss, and the unfinished `let` above.
- **F# rejects, we accept:** `and set` before the `get` body's block has ended; `{ x⏎ with }`; `do { …⏎ } |> f` and `do (1⏎ ), 1` with the
  closer left of the block; in a type, members of `interface K with` at the `interface`'s own column; ` v = 1` followed by a declaration further left (like #2293).
- **F# accepts, we reject:** `interface {| A : int |}`; `member _.M | () = 1`, also with `as ()` and `, ()`; `member _.M(X = 1) = 1`;
  `static member 1 = 2`; `|> do f`; `[<A>] do ()` and `extern` in a type; `#light` before `module`.
- **We give another tree:** `member _ = 1`; two members on one line in a type (near #2242).
- **Lex filter:** other tokens than F#'s for a value binding whose `let` body stands left of its `interface`. F# rejects that code.
- **Base files:** 14 other grids' are out of date, because `main` has improved since. Regenerating them shrinks them.
