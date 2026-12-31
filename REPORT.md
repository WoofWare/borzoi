# #2453, first part: words like `#endif!` in an inactive branch

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for review.** Branch `claude/glued-words-in-inactive-branches-2453`, one commit, `72eeec280`, on `main` at `d38521197`.

F# accepts this file if `U` isn't defined, and `main` rejects it:

```fsharp
#if U
#endif!
#endif
```

**In an inactive branch we now use F#'s own rules to decide which lines are directives.** No valid file is newly rejected in 197,640 generated ones, and 1,985 that `main` rejects are accepted.

## The rules

In an inactive branch, F#'s lexer has a rule for each directive, and one that skips a word (a run of anything but spaces and line endings). The longest match wins. I asked F# about each form:

| line | F# in an inactive branch | `main` |
|---|---|---|
| `#endif!`, `#endif(* c *)`, `#endif<TAB>X`, `<TAB>#endif!` | text | an `#endif`, with an error |
| `#endif X`, ` #endif!` | an `#endif` with extra text (FS1171) | the same, but with no error if it's nested |
| ` #endifX`, ` #endif5` | the same, FS1171 | text |
| `#endifX` | text | text |
| `#elif(U)`, `#elif` alone | text | an error |
| `#if(U)`, `#if` alone | text | text |

`#else` follows `#endif`. All of this is now as in F#.

## Three things that go past "take the line"

Each was needed, and each has a small example:

1. **We skip a directive after a carriage return without a line feed, in text that we're already skipping.** This is F#'s rule too. It was part of my 2106 branch. Without it, this change newly rejects valid files of the kind that you found: `#if U\n"""\r#if !U\r\r\n#endif!\n#else\n\n#endif\n`. `main` accepts that only because it misreads two lines that cancel out. **If a directive itself ended in the carriage return,** as in your second finding, we read the lines after it exactly as `main` does. So `#if U\r#endif\nlet x = 1\n` still keeps `x`.
2. **We report the extra text after a nested `#endif X` or `#else X`.** That's the second part of #2453, which you wanted to leave out. But we now find the directive in a nested ` #endifX`, and without the error we would newly accept that invalid file. It's one condition.
3. **After reporting extra text, we read the next line as active code,** as F# does. That's half of the last part of #2453 (the half with extra text; the half with a carriage return stays out). I tried the change without it. It loses a declaration that F# and `main` keep: `x` in `#if U\n#if U\n#endif!\n#else X\nlet x = 1\n`.

So of #2453, these are left: a carriage return in ordinary code, and the line after an FS1171 for a carriage return.

## Tests

- **New: `we_find_the_same_directives_as_fcs_in_an_inactive_branch`.** 17,600 sources: `#if`, `#elif`, `#else` and `#endif`, each followed by every printable ASCII character and by longer text, with five indents, one and two `#if`s deep, and with none to three `#endif`s after. The verdict and the tokens are F#'s in every one.
- **New: `a_bad_directive_does_not_hide_the_declarations_after_it`.** Five broken files, in which we keep every top-level `let` that F# keeps. They include your second finding, and what the independent search found.
- **One old expectation was wrong, and I changed it: `bare_elif_is_not_gated`.** It wanted an error for a bare `#elif` in `#if FOO\n1\n#elif\n2\n#endif\n`. F# accepts that file, at F# 10 and at preview, as the branch is inactive. The test now asks F# itself, for that file and for one with an active branch, where the bare `#elif` is an error. Its main claim (that a bare `#elif` never gets the version error) stays.
- **`directive_run_grid`'s list:** 26 lines go, and 184 list fewer differences. **Four list one more:** a second `#else #if U`, after an `#else` that already had extra text. F# fails at the second `#else`, and then reads the ` #if U` after it as another `#if`. That's #1335's subject. Both sides reject those four files.

With `main`'s code, the first of these and the grid fail. I didn't run the second there, as `main` keeps most of those `let`s: it's there to stop a later change from losing them.

## Declarations

On a grid of 11,136 sources like the one in the test, no declaration that F# and `main` keep is lost, and 1,936 sources get one back.

On 111,414 random mixes of directives, nearly all broken, 78 lose one and 2,732 get one back. **Each of the 78 has either a carriage return without a line feed (35), or a word like `#elseX` (43).** `main` misreads such a word in active code when it's indented: it rejects the valid file ` #elseX\nlet x = 1\nlet y = 2\n`. I read about twelve of the 78, not all.

## Files that we newly accept and F# rejects

297 of the 197,640. In 294, `main` has no error at the place of F#'s first one. In the other three it has one there, and it's wrong: it says that an `#if` has no `#endif`. I read one to three of each kind:

| F#'s first error, by its number | sources | smallest example |
|---|---|---|
| FS1171 at a carriage return (#2106) | 182 | `#if U\n#endif!\n#endif\r` |
| a bad condition in an inactive `#if` or `#elif` | 88 | `#if U\n#elif\n#if //\n\n#endif\n#endif\n` |
| a carriage return in ordinary code, or a directive after one | 27 | `#if !U\n#else\n#warnon 1\r\r\n#else!\n#endif\nabc\r\r\r\n` |

## The independent search

One subagent got the code and the claim, without my reasoning. It ran about 280,000 sources of its own, of which about 64,000 are valid. They cover every character below U+0250 around each word, strings and comments that contain directives, and every well-formed shape of up to six directives with an odd line in each gap.

- **Valid files newly rejected: none.** Nor did it find a wrong tree in a valid file, a line that we take and F# doesn't, or a new panic.
- **It found one lost declaration, in code that a person might write.** Fixed, and in a test:

  ```fsharp
  let l = [
  #if U
      1
   #elseif V
      2
  #else
      3 ]
  #endif
  let z = 1
  ```

  F# reports the ` #elseif V`, and then the `#else` as a second one, and keeps `z`. We made the code after that `#else` inactive, never found the `]`, and lost `z`.
- **I ran its search for lost declarations again after the fix.** In 30,000 broken files, four lose a declaration and 2,271 get one back. I read all four:
  - Two have a second `#else`, or an `#elif` after an `#else`, inside a list or an interpolated string, with no extra text before it. If we followed F# there, we would keep declarations at the top level that F# drops.
  - One has an indented `#elseX` in code that is already active (#1335).
  - One has an indented `#elseX` in a nested `#if`. After it, F# forgets the inner `#if`, and we don't. So we match the next `#endif` and `#else` with different `#if`s.
- **It pointed out a limit of the unit tests.** The reference that they compare the lexer with uses the same rules from the same code. So they can't catch a mistake in the rules. The comparisons with F# can.

## Collision with #1335

**Yes, they'll collide.** `claude/else-endif-outcomes-1335` changes the same functions in `driver.rs` and `line.rs`. It conflicts with this branch in three files, and with `main` alone in the same three.

- **They agree** on `#else` and `#endif` in an inactive branch: its `dead_code_takes` has the same longest-match rule, and it also goes on with active code after extra text.
- **This branch has more of the inactive side:** ` #endifX`, `#elif(U)`, and the carriage return.
- **It has the active side,** which this branch leaves alone, and more exact places for the errors.

So whoever finishes #1335 can drop its inactive half and keep the rest.

## Checks

- `cargo fmt --check`; clippy over the workspace, and for `borzoi-cst`'s library alone; the docs of `borzoi-cst`
- `borzoi-cst`: 1,374 unit tests, all 4,344 integration tests, and every sweep in `tools/ci/corpus-sweeps.sh cst`. No other manifest moves
- `borzoi`: all 2,094 tests. `borzoi-generator` and `borzoi-print`: 67 tests
- `borzoi-oracle-harness`: 307 tests

The unit tests, the sweeps, the docs, the library's clippy and `borzoi-oracle-harness` ran before I changed `bare_elif_is_not_gated`. Nothing but that test file changed after them.

## What I didn't check

- The whole-project gate (`project-corpus-gate.sh`), the tests of `borzoi-sema`, and anything on macOS.
