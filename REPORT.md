# Object expressions with more than one interface: #2019, #1858 and #1862

One rule fixes all three issues, so there is one branch and one report. I never made
`claude/interface-after-binding-1858` or `claude/second-interface-1862`.

**Commit:** `d3ec75e` on `claude/interface-right-of-new-2019`, one commit on top of `main` at `8b51c73`.

**This is ready to read, but the lint checks and the full `cst` tests are still running on it.** They passed on the
version before the last fix. I'll update this file when they finish.

## What was wrong

F#'s `objExpr` rule in `pars.fsy` names the layout tokens that may stand between the parts of an
object expression. Our parser guessed at them, and each issue is a place where it guessed wrong:

- **#2019:** an `interface` further right than the `new` leaves a second block-end token, which we didn't take.
- **#1858:** after `with X = 1`, the binding's own block has to end before the `with` does. We didn't end it.
- **#1862:** when members are no further right than their `interface`, F# opens no block for them, and our
  member loop took the next `interface` for a member.

The parser now takes those tokens where the grammar names them, and reports any others.

## What it claims

- For every layout I tried that F# accepts, we accept it and give the same tree. We reject the ones F# rejects.
- `interface I with X = 1` now has its bindings in the tree, as `InterfaceImpl::bindings`. We never read them before.
- We now reject two things that we wrongly accepted: an `interface` inside a `with` block that is still open, and
  members that an object expression can't have, such as `let`.

## What it doesn't claim

- The lex filter does what it did before. It now also records where it dropped each `}`, because a layout token at
  a `}` can belong to either side of it.
- For texts that F# rejects, we sometimes get other layout tokens, or lose a declaration that F# keeps.
  `obj_expr_interface_grid.txt` lists 161 of these: 107 with other tokens and 54 with lost declarations.
- Sema records nothing inside an interface's value bindings, as it already did for the base type's.
- The published facades (v4.6 to v11) don't offer the new accessor. Adding it would change their wire schemas.

## A regression that the sweeps found, now fixed

An earlier version of this commit, `c63ccf4`, broke something that `main` gets right. With a stray `}` after an item in a
type, as in `let a = 1 }`, the declaration after the type landed in the wrong module. I had let the check for an
object expression's `}` run for a type's members too. Neither my own texts nor the subagent's showed it; the
`recovery` sweep did, on one text in 12,000.

The check now applies only to object expressions. `recover_stray_brace_after_a_type_member` crosses 14 items, 3 things
that can follow and 3 kinds of module, and compares the 39 texts where F# keeps the declaration in its module. It fails without
the fix. Over all 126 texts we now differ from F# on the same 10 as `main`.

## How I know

Everything was compared with F# (`fcs-dump`): the verdict and the tree, and the lex filter's tokens where I say so.

| Texts | `main` | This commit |
| --- | --- | --- |
| 25,308 layouts (43,236 by the end) | 4,803 wrongly rejected, 172 wrong trees, 1,372 wrongly accepted | no differences in 43,236 |
| 8,108 odd texts: every language version, separators, comments, CRLF, `#if`, odd members | 1,844 wrong | no differences |
| 28,075 layouts that F# rejects | 1,891 wrongly accepted | those are rejected, and none loses more declarations than on `main` |

- In the texts that F# accepts, our lex filter's tokens are the same as F#'s.
- The three runs above used throwaway tools on earlier versions of this code. **I didn't repeat them on the final
  commit.** The permanent test below is in the `cst` tests, and passed on `c63ccf4`.
- **The permanent test** is `parser_diff_obj_expr_interface_grid.rs`, the crossed test that the brief asked for. An
  earlier version of it, run on `main`'s parser, failed with 2,026 differences in texts that F# accepts. Here it has none.
- **Undoing each part:** I switched off the 15 parts of the change one at a time. For 14, tests failed at once. No
  test covered the last one, ending leftover blocks in broken code, so I added cases, and now its removal fails too.
  This was before the stray-brace fix, whose own test I also ran without the fix.
- The test skips the token comparison for `f -1 {`: F# joins the sign to the number in its lex filter, and we do it
  afterwards. The verdict and tree are still compared.

## Manifest lines that moved

All of them are improvements or new entries:

- `parser_corpus_diff.txt`: `seqcore.fs` has #2019's layout and loses its false errors. In `Object - Class 06` to
  `09`, the unfinished last member no longer reads past the `}`; 08 and 09 now match F# exactly.
- `composed_programs.txt`: 11 lines gone and none new. We wrongly accepted 9 of those texts, and put two declarations of a
  tenth in the wrong place.
- `infer_corpus_dump.txt` (sema): `seqcore.fs` only. We now read `let mutable shouldDisposeOriginalAtTheEnd = true`, and type it `bool`.
- `accessor_coverage.txt`: one line for the new accessor.
- `obj_expr_interface_grid.txt`: new.

Two tests that pinned our old leniency now check that we reject the text, as F# does. I removed the matching entry
from `docs/parser-plan.md`. The test projection used to drop an extra interface's bindings silently on F#'s side,
which hid the missing bindings. It now compares them.

## What the subagent tried and found

It ran about 590,000 texts over every language version, without my conclusions. It reported no text that `main` got
right and we now get wrong, but it missed the stray `}` above. It found two gaps, both already on `main`, and I fixed both: an enclosing `do` after the brace
(`while { … } do z`), and `end end`.

I then re-ran the 6,257 texts it had flagged:

- 403 that we used to reject wrongly are now right.
- 724 that F# rejects still lose more declarations than on `main`. For 426 of them `main` loses the same with `(1)` in place of the
  object expression, so that is our general recovery. The other 298 or so are mostly an unfinished `let` or `with`
  inside `with X =`, an unclosed inner bracket, or a stray `)` after an open block.
- 425 that both of us used to reject are now accepted by us and still rejected by F#. They contain older flaws (the
  first list below) that `main` hid by failing earlier.

It didn't look at `.fsi` files, sema's behaviour, the printer, the facades, token-by-token layout or the positions of errors.

## Checks

**On `d3ec75e` itself**

| Check | Result |
| --- | --- |
| Sweep `infer-corpus-dump` (sema) | passes; its manifest moves |
| `cargo fmt --check`, workspace Clippy, featureless Clippy and strict docs for `cst` and `sema`, facade locks | **still running** |
| Full `borzoi-cst` tests | **still running** |

**On the same change over the `main` before (`7ffdad0`)**

| Check | Result |
| --- | --- |
| Sweep `recovery` (cst) | passes; its manifest moves |
| Sweep `parser-corpus-diff` (cst) | passes; its manifest moves |

**On `c63ccf4`**, which is this commit without the stray-brace fix, over `39acbb9`

| Check | Result |
| --- | --- |
| fmt, workspace Clippy, featureless Clippy, strict docs, facade locks | pass |
| Full tests: `cst`, `print`, `print-wire`, `syntax-wire`, `astgen`, `oracle-harness`, `sema`, `borzoi` (the server), `corpus-diff` | pass |
| `cst` sweeps | all pass but `recovery`, which **failed** and found the regression below |
| `print` sweep | passes |
| `sema` sweeps | all pass but `infer-corpus-dump`, whose manifest wasn't updated yet |
| Server sweeps `lsp-parser-corpus`, `path-equal-buffers`, `xml-doc-shipped`, `xml-doc-source` | pass |

**Left to CI:** the server's `inheritdoc` sweep and the ones after it, and the whole-project gate, which never started here.

## What I didn't check

- `.fsi` files (an object expression can't stand in one), and where our errors are placed compared with F#'s.
- Clippy and docs for crates I didn't touch, beyond the workspace clippy run.
- The msbuild and nuget sweeps, which don't depend on the parser.
- No codex review, as the rules say.

## Follow-ups worth an issue

`main` gives the same answer on all of these.

**F# rejects, we accept**
- `and set` before the `get` body's block has ended: `member _.P with get () =⏎ 1 and set _ = ()`. Types do it too.
- `member _.P with get () = 1 and` with nothing after it, and `member _.P with }`.
- `{ new T() :> T with member … }`, `{ new T() :> T interface I }` and `{ new T() = 1 interface I }`.
- `do (1⏎ ), 1`.
- In a type, members of `interface K with` that stand at the `interface`'s own column.
- ` v = 1` followed by a declaration further left (like #2293).

**F# accepts, we reject**
- `interface {| A : int |}`
- `member _.M | () = 1`, also with `as ()` and `, ()`; `member _.M(X = 1) = 1`; `static member 1 = 2`
- `|> do f`
- `[<A>] do ()` and `extern` in a type
- `#light` before `module`

**We give another tree**
- `member _ = 1`
- Two members on one line in a type (near #2242)

**Other**
- For a value binding whose `let` body stands left of its `interface`, the lex filter's tokens differ from F#'s. F# rejects that code.
- `tools/cst-grid-base.sh` can't build this branch's tests over an older `main`, because they use the new accessor.
  That goes away once this is merged.
