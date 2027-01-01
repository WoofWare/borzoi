# Report: #2231, only the panic (restart)

**Commit `26ed0ba`** on `claude/a-bad-character-ends-the-members-2231`, one commit on the newest
`origin/main`, `af351f7`: 103 lines of product code in five files. It restarts
`claude/parked-no-panic-on-a-bad-character-2231`, after five rounds there, with the narrower claim
of the independent review.

## The claim

No character that starts no token makes the parser panic or drop the rest of the file. Where one
follows attributes and the parser finds no member there that can carry them, the type's members
end at that character, and parsing goes on after the type. The rest of the type's body is an error
in one piece, and none of it is left to the module.

**What it gives up:** the members after such a character in the same type. `main` loses them too,
with everything else up to the end of the file.

## Round 1 of the restart

Fixed as you described. `skip_rest_of_member_block` takes every token up to the one that closes the
body, in one loop forward, and reports one error over all of it.

- **The parser had a function for this**, `skip_to_enclosing_block_end`, but it isn't safe here. It
  counts from the cursor, and a broken `[<` may have taken a layout token before that. Then it
  would run on, and drop the rest of the file. The new one goes by the block depth at the start
  of the members, from the table that the parser already has.
- **A `struct … end` has no layout token of its own**, so there the `end` closes the body. My first
  version ran past it and took the next `let` into the type. That's the second half of the code,
  and a test holds it.
- **A `struct` with no `end`** still takes what follows it, as on `main`: by F#'s tokens that body
  goes on to the end of the file.

The tests:
- `the_rest_of_the_body_goes_with_the_members`: the grid's 5,780 files and 408 new ones (six kinds
  of type, with a body below the character). Wherever the members end like this, no declaration of
  the module starts on a line that's indented further than the type, and `let after` is kept.
  It goes by indentation, and not by F#'s tokens.
- `a_class_let_past_a_bad_character_is_no_module_value`, in `sema`: your program, with the outer
  `local`.
- `types_that_end_at_a_bad_character_are_skipped_once_each`: 3 and 50 such types have exactly 3
  and 50 times the nodes and errors of one.

Without the skip, or without the stop at `end`, the first of these fails.

**What it doesn't claim:** linear time. The parser looks for a missing `>]` up to the end of the
file, on `main` too, which has an issue of its own.

## What changed from the parked branch

- The loop that read on inside the type is gone, with its test and its paragraph in the message.
  In its place is the reviewer's diff, with round 1's skip in it.
- `bump_approved_keyword` and its seven uses are unchanged.
- Two new tests:
  - `a_bad_character_after_attributes_ends_the_members`: no `inherit` or `interface` comes from
    such a run, `let after = 1` is kept, and each bad character lies in an error.
  - `a_bad_character_in_a_broken_attribute_is_met_once`: 3 lines and 50 lines of
    `[< \ [< inherit B` both give one attribute list. That holds round 5's case without a clock.
- **The number of files was wrong.** The grid has 5,780, and not 5,440.

## How I know

- **The reviewer compared their diff with `main`** over 2,318,984 parses, in a release build and with
  debug assertions: 503 and 2,100 panics on `main`, and none with it. No parse loses text. **That was
  before round 1's skip**, and nobody has repeated it. The skip is only reached where that diff
  ends the members, so no other tree can change.
- The grid: no panic and no lost text in the 5,780 files, at any file kind or language version, and
  each has an error.
- Leaving out the `break` and the skip fails four of the grid's tests, and a named file in
  `parser_panic_sweep`.

## Checks

Just before the rebase onto `af351f7`:
- `cargo fmt --check`, and Clippy on `cst` and `sema` with all targets and features: passed.
- The grid and `parser_panic_sweep`: 13 passed. `sema`'s `resolve_member_bodies`: 19 passed.

All `cst` tests, the `parser-corpus-diff` sweep and `layout_perturbation_sweep` are running on this
commit. The last one puts backticks into the skip in many more ways. I'll add the results here.
On the version before round 1, all `cst` tests and the corpus sweep passed.

**Left to CI:** the other sweeps, and everything that depends on `cst`.

## Issue to file

> **cst: after a stray token in a class, the class's `let`s become the module's**
>
>     module Test
>     let local = "outer"
>     type T() =
>         @ x
>         let local = 1
>     let after = local
>
> We end the type at the `@` and hand the rest of its body to the module. So the module has a
> second `local`, and the last line goes to that one. F# has no such `let` in the module.
>
> The same happens after `)`, `1 + 2` and `open X`, also with a `let a = 1` before them in the
> class: I tried ten such files, and we give the class's `let` to the module in all of them. F# does
> so in two, where the `open` comes first in the body.
>
> `skip_rest_of_member_block` in `decls_member.rs` does this for a bad character after attributes.

## PR text

TITLE: Don't panic on a character that starts no token (#2231)

The parser panicked on this, in a release build:

    type T with
     [<
    `
    let x = 1

It looks ahead in the raw tokens for what the attribute list belongs to. The backtick starts no
token and ended that look-ahead, as the end of the file does, so the parser dropped the rest of the
file. Then it came to the `let`, whose text was gone.

Now the type's members end at that character, and parsing goes on after the type. The rest of the
type's body is an error in one piece. Before, it was lost with the whole rest of the file. None of it
is left to the module, or a class's `let` would become the module's, and hide another of its name.

With debug assertions it also panicked where a bad character stands between two keywords, such as
`member` and then `` `val `` on the next line. It now reports the missing keyword. A release build
gave an "internal parser error" there, and the same tree.

How it was checked: 2.3 million parses with a bad character in them, on a version that still left the
rest of the body to the module. 503 panicked before in a release build and 2,100 with debug
assertions, and none did with it. 5,780 generated files put a
bad character before each keyword that starts a declaration or a member.

This doesn't claim linear time: the parser still looks for a missing `>]` up to the end of the file.

This is a restart of `claude/parked-no-panic-on-a-bad-character-2231`, which took five rounds. That
branch also read on inside the type, which the issue doesn't need. This one took (number of rounds, to fill in).
