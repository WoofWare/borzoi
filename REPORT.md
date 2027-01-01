# #2019: an object expression whose next `interface` is right of its `new`

**Commit:** `56b1c3047` on `claude/interface-right-of-new-2019`, one commit on top of `main` at `d6fdcd59b`. `main` has gained two
commits since, and it merges with them without conflicts.

**Ready for round 3. Codex's finding is fixed.** #2019 did fall out as a small change, so this branch is now only that: the fix, a
small result type for it, and the test. The rest of what you reviewed, for #1858 and #1862, is on `claude/interface-after-binding-1858`, on top of
this one, with its own report (`1858`). The four findings of round 1 are all about code on that branch.

## The bug and the fix

    { new I with
                  member this.M a = a
       interface J with
                  member this.N = 1 } |> id

F# accepts this, and we rejected it at the `|>`. The second `interface` is further right than the `new`, so the first `with` is
still open there, and the lex filter ends it only at the `}`. F#'s grammar has a place for that end after the interface's own
(`objExprInterface: interfaceMember appType opt_objExprBindings opt_declEnd`). We left it in front of whatever follows
the `}`. Now we take it, if it starts no later than the `}` and the members haven't already taken it.

## Round 2's finding

Codex was right. After an `end`, `parse_with_augmentation_members` takes the block's end that follows too, which fills both places, so mine
was a third. It now returns whether it did that (`AugmentationEnd::took_both_ends`), and then we take no more. Your example is rejected again.

The grid has "how the members are closed" as a dimension: by nothing, by an `end` on their line, and by an `end` on its own line, for the
base and for each of up to three interfaces. The version you reviewed was worse than `main` in 168 of those cells. Now none is.

**`main` does this wrongly in other places, and I left them alone.** The grid's list grew from 97 to 163 entries with the new dimension, and every one
is on `main` too. For instance, both accept this, where the `interface K` comes after a block that is still open:

        { new T() with member _.M = 1
            interface I with member _.M = 1
                interface J with member _.M = 1 end
          interface K with member _.M = 1 } |> id

## What it costs: broken code that is now accepted

**405 texts that F# rejects go from rejected to accepted** in the wider sets below. For example:

    { new T() + 1 with member _.M = 1
        interface I } |> id

`main` rejected these only because of this bug. I took what follows the `}` off the 372 that are in the three closed sets, and `main`
accepts every one. So they are older flaws that this bug hid: a base that is more than a constructor call, members that an
object expression can't have (`val`, `inherit`, `do`, `new`), and an `interface` in a block that is still open. The next branch
rejects all but 1 of the 405.

## What it doesn't cover

- An `interface` after a value binding whose right-hand side has its own block (#1858).
- An `interface` after members that are no further right than their own `interface` (#1862).
- `{ new T⏎  interface I … }`, with no arguments and the `interface` level with the `new`.
- `{ new U({ new T() interface I }) with … }`, where the inner object takes the outer `with`.

The next branch is meant to fix all four, and its grid has cells for each.

## How I know

**The new grid,** `parser_diff_obj_expr_interface_grid.rs`, is the sweep that the issue asks for. It crosses the columns of up to three
interfaces with the members of each `with`, the base call, what encloses the braces and what follows them. Each cell
is compared with F#: verdict, tree and layout tokens.

| The grid | `main` | now |
| --- | --- | --- |
| Differences in texts that F# accepts | 4,126 | 0 |
| Differences in texts that F# rejects | 163 | the same |

The grid is registered in `tools/cst-grid-base.sh`, has a base file, and accepts no loss against `main`.

**The wider sets** from before, with throwaway tools, on the final code (the `main` they're compared with is `3605cf1`):

| Texts | now right | newly wrong in valid code | newly accepted, F# rejects |
| --- | --- | --- | --- |
| 101,252 layouts | 2,095 | 0 | 238 |
| 21,793 odd texts | 574 | 0 | 96 |
| 28,075 layouts that F# rejects | none are valid | none are valid | 38 |
| 80,000 random programs | 42 | 0 | 33 |

In the random programs, 5 broken ones lose fewer declarations than on `main`, and 7 lose more.

**Undone,** the whole fix makes the grid fail with those 4,126 differences. Without the check against the `}`, 48 cells are worse than on `main`.

## What the subagent tried and found

It worked on an earlier version, with the code and the issue, and ran about 284,000 texts. **It found a real defect, now fixed.** My first small version took the
extra end without looking where it stands. In this broken code the `in` gives one after the `}`, which ends the outer `let`, and we lost
the `type`:

    let [<A({ new T() interface I } in 1)>] q = 1
    type After = int

I had dropped that check because none of my own texts needed it. The grid now has these cells. On the 10 texts that the subagent gave for it,
we now answer as `main` does.

I then ran its seven sets again on the final version. Leaving out the texts with a `#`, which `main` itself has since learned to read
differently, there are 215,021:

- **Valid code:** nothing that `main` has right is now wrong. 6,718 more are right. 16 go from rejected to a wrong tree, and the subagent
  traced all 16 to older tree bugs, such as `member _ = 1`.
- **Broken code:** 954 are newly accepted. It traced nearly all to the flaws above, or to others that `main` has outside the object, such as a
  first line that starts one column in. 439 lose fewer declarations than on `main`, and 82 lose more.
- **Why some lose more:** it found that `main` loses the same declarations in nearly all of them once the leftover end is gone. The likeliest in half-typed code
  is a declaration indented under the object expression: `let f = { new T() with member _.M = 1⏎            interface I }⏎  type Q = int`.
- **Not explained:** four long, heavily broken texts. The one it reduced loses a stray expression after an unmatched `]`.

It didn't try signature files, tabs, `#light "off"` or CRLF.

## Manifests that moved

Both for `seqcore.fs` only, F#'s own file with this layout:

- `parser_corpus_diff.txt`: we keep 50 of its 51 declarations, and had 48.
- `infer_corpus_dump.txt` (sema): what we infer there changes with them.

## Checks

| Check | On | Result |
| --- | --- | --- |
| fmt, workspace Clippy, featureless Clippy and strict docs for `cst` and `sema`, facade locks | `56b1c3047` | pass |
| All `cst` tests, with every grid | `56b1c3047` | pass |
| Sweeps `recovery`, `parser-corpus-diff`, `infer-corpus-dump` | `56b1c3047` | pass |
| Sweeps `parser-corpus`, `decl-sequence-streams`, `print-roundtrip`, `attr-resolution`, `silent-region` | `e342512` | pass |

`e342512` is an earlier version, without the two checks on the extra end.

**Left to CI:** the other crates' tests, the other sweeps, and the whole-project gate.

## Order

As agreed: this, then `claude/and-after-an-accessor`, then `claude/interface-after-binding-1858`, then `2242`. `2242` can drop its special cases for an object
expression's members with no block (`in_block`, `before_brace`, `next_interface`) once `1858` lands, and its check on the end of a property's accessors
(`close_accessor_clause`) once the accessors do. That's from reading its diff; I haven't merged them.

**For the pull request's text:** Some broken code is now accepted that we rejected only because of this bug, such as
`{ new T() + 1 with member _.M = 1⏎ interface I } |> id`. We already accept it with nothing after the `}`, and the change for #1858 and #1862 rejects it.
