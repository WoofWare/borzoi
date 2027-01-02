# Report: #2231, only the panic (restart, round 3)

**Commit `c3a98e4`** on `claude/a-bad-character-ends-the-members-2231`, one commit on the newest
`origin/main`, `c453d54`: 70 lines of product code in four files. It restarts
`claude/parked-no-panic-on-a-bad-character-2231`, after five rounds there.

## The claim

No character that starts no token makes the parser panic or lose text. Where one follows attributes
in a type's body and the parser finds no member there that can carry them, everything from there to
the end of the file is one error.

**What it gives up:** every declaration after such a character. `main` reads none there either.

## Was your description of `main` right?

Yes: it drops everything from that character on. Three details, none of which changes the design:
- **The text is in the tree on `main` too**, as error tokens, with an error for each. New is that it's
  one error, and no panic.
- **`main` panics whenever a declaration follows.** In none of the 3,362 files that it gets through
  does one with text come after the character. So "main's declarations" and "none after the
  character" are the same condition, and the test in the repository asserts the second.
- In 501 of those files `main` has declarations of no text at all after it. We don't make those.

## What changed since round 2

- `skip_rest_of_member_block`, the part for `struct … end`, the change in `decls_type.rs`, the test in
  `sema` and the tests about what follows the type are gone. So are all three findings.
- In their place, `take_rest_of_file_as_error` puts what's left into the tree, reports it once, and
  leaves nothing to read. There's no end to look for, and it happens at most once in a file.
- `bump_approved_keyword` and its seven uses, the grid and the sweep are unchanged.

## How I know

I compared this with `main` (`af351f7`) over 2,898,490 parses, in both builds: the grid's files, and
a bad character in nine ways at each gap of the tests' snippets.

| | release build | debug assertions |
|---|---|---|
| panics on `main` | 504 | 2,114 |
| panics now | 0 | 0 |
| same tree and errors | 2,893,014 | 2,893,014 |
| changed, and didn't panic on `main` | 4,972 | 3,362 |

- **In all 4,972, every node with text in it is `main`'s**: the same kind, at the same place, with the
  same tokens, no more and no fewer. I compared them node by node, in a release build.
- 1,610 of them have only another wording: "expected `val`" for an "internal parser error".

In the tests:
- `nothing_is_read_past_a_bad_character_that_stops_the_parser`: the grid's 5,780 files and 280 more,
  with lambdas, brackets left open, `struct`, repeated attributes and nested modules after the
  character. Where the parser stops, it does so once, the error goes to the end of the file, and
  there is no node from there on, but only error tokens and trivia.
- No panic and no lost text in the grid, at any file kind or language version, and an error in each
  of its files.
- Eight named files in `parser_panic_sweep`, and six new fills in `layout_perturbation_sweep`.

## Checks

On this change, before I rebased it from `af351f7`, without a conflict:
- `cargo fmt --check`, and Clippy on `cst` with all targets and features: passed.
- The grid and `parser_panic_sweep`: 9 passed.

On this commit, on today's `main`:
- All `cst` tests, the grid among them: 5,881 passed, none failed.
- The `parser-corpus-diff` sweep: passed, 4 of 4, and no manifest moves.
- `layout_perturbation_sweep`, with the new fills, on a debug build: passed.

**Left to CI:** the other sweeps, and everything that depends on `cst`.

## Issues to file

> **cst: read on after a bad character that follows attributes in a type**
>
>     type T() =
>         [<A>] ` x
>         let local = 1
>     let after = 1
>
> Everything from the backtick to the end of the file is one error. F# keeps what it can. Seven
> rounds of review on #2231 tried to go on from here, and each fix broke something else. What they
> taught:
>
> - The look-ahead for a member passes over bad characters, and the cursor stands on one. So each
>   character became an `inherit` of its own. The two have to agree on where the characters are,
>   rather than being brought together at each caller.
> - Ending the type at the character hands the rest of its body to the module. A class's `let` then
>   becomes the module's, and hides another of its name.
> - Skipping to the end of the body needs that end, and the layout tokens don't give it simply:
>   - an `OEND` may close a lambda or a `match`, and not the `with` of the type;
>   - `struct … end` has no layout token of its own, and without the `end` its body goes on to the
>     end of the file;
>   - a broken `[<` may already have taken a layout token, so counting from the cursor is wrong;
>   - the lex filter swallows `)`, `}`, `type` and `module`, which stay in the raw tokens. What's
>     left of them there can hide the next declaration.
> - The look for a missing `>]` goes to the end of the file. Done once per type or per line, that
>   takes quadratic time.
>
> The branch `claude/backtick-attribute-panic-2231` takes another way: the parser sees such
> characters in neither stream, so there's nothing to go past. It isn't finished.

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

Now everything from such a character to the end of the file is one error, where the character
follows attributes in a type's body and no member comes after it that can carry them. No declaration
is read there, as before in the files that didn't panic. Going on after the character needs the end of
the type's body, and that's for another change.

With debug assertions it also panicked where a bad character stands between two keywords, such as
`member` and then `` `val `` on the next line. It now reports the missing keyword. A release build
gave an "internal parser error" there, and the same tree.

How it was checked: 2.9 million parses with a bad character in them, before and after. 504 panicked
in a release build and 2,114 with debug assertions, and none does now. Every other file has the same
declarations as before.

This is a restart of `claude/parked-no-panic-on-a-bad-character-2231`, which took five rounds. That
branch read on after the character, which the issue doesn't need. This one took (number of rounds,
to fill in).
