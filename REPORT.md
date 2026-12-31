# #2453, first part: directives in an inactive branch

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its second review.** Branch `claude/glued-words-in-inactive-branches-2453`, one commit, `9bb81592d`, on `main` at `7fcb15a3a`.

## The three findings

I checked each with F#, and each was right.

**1 and 2 have one cause, and one replacement fixes both.** The driver now holds F#'s own state (`Conditionals` in `driver.rs`):

- the `#if`s that F# has entered, each with the last directive it read there (`#if`, `#elif` or `#else`)
- while it skips, the nested `#if`s that it only counts. F# throws that count away when it goes back to active code, and so do we.

The entry for every `#if`, its three flags, and my two flags for "after extra text" and "after a carriage return" are gone. It's a clean swap, not a rewrite of the driver: the source is 77 lines shorter than in my last version.

- **Finding 1:** we report the extra text and nothing else, show no `ghost`, and keep `real`.
- **Finding 2:** we now skip `#else!` and the comment as F# does. **But your exact example still loses `real`, for another reason.** In `#if !U\rlet a = 1\n…\nlet real = 2`, our parser takes `let real` for the body of `let a`. That's #2275, not the lexer. With nothing after the carriage return, `real` is kept, and that's in the test.
- **Finding 3:** the error covers only the extra text, in active code as well. The new test now compares the errors' places. It leaves out one: for an `#if` that is never closed, F# puts the error on the last directive that it skipped, and we put it on the `#if`, as `main` does.

## The figures again

Same files as last time.

**Valid code,** 197,640 generated files:

| F# | `main` | now | last time | this time |
|---|---|---|---|---|
| accepts | accepts | **rejects** | 0 | **0** |
| accepts | rejects | accepts | 1,985 | 1,985 |
| rejects | accepts | rejects | 1,547 | 3,774 |
| rejects | rejects | accepts | 297 | 846 |

Of the 846, 721 have FS1171 for a carriage return as F#'s first error, which #2106 adds. 91 have a bad condition in an inactive `#if` or `#elif`, and 34 have a carriage return in ordinary code or a directive after one. `main` rejected them because it had matched directives wrongly.

**Declarations,** 111,414 random files, nearly all broken:

| | last time | this time |
|---|---|---|
| files that get one back | 2,732 | **3,844** |
| files that lose one | 78 | **345** |
| … with a word like `#elseX` | 43 | 43 |
| … with a carriage return without a line feed | 35 | 302 |

**The lost ones went up, not down,** and I looked for the reason:

- After `#if U\r`, F# reads the rest of the line as active code, and now we do too. In `#if U\rlet q = 1\n#endif\nlet last = 1\n`, `main` skips `let q` and keeps `last`. We now read both, as F# does, and then our parser drops `last`. It's a `let` left of the one before it, with no separator between: #2275.
- **I put #2275's change on top in a scratch copy, and the 345 fell to 173.** The ones left that I read have a third `let` in a row (#1493).
- The 43 didn't move. `main` misreads an indented `#elseX` in active code (#1335), and so do we.
- On the grid of 11,136 sources with no carriage returns, still none is lost, and 1,936 files get one back. But #2275 can also cost a declaration without a carriage return: see the independent search.

I could keep the old number by reading code after a lone carriage return as `main` does. But that's the flag from finding 2.

**Declarations that we show and F# doesn't** (`ghost`): in 15,000 of the broken files without a carriage return, 634 newly show one and 472 no longer do. `main` shows one in 10,063 of them. In those that I read, F#'s parser had given up at an earlier error, such as a second `#else`, and dropped everything after it.

## The rules

In an inactive branch, F#'s lexer has a rule for each directive, and one that skips a word (a run of anything but spaces and line endings). The longest match wins:

| line | F# in an inactive branch | `main` |
|---|---|---|
| `#endif!`, `#endif(* c *)`, `#endif<TAB>X`, `<TAB>#endif!` | text | an `#endif`, with an error |
| `#endif X`, ` #endif!` | an `#endif` with extra text (FS1171) | the same, but with no error if it's nested |
| ` #endifX`, ` #endif5` | the same, FS1171 | text |
| `#endifX`, `#if(U)`, `#if` alone | text | text |
| `#elif(U)`, `#elif` alone | text | an error |

`#else` follows `#endif`.

**What this covers of the rest of #2453:** the extra text after a nested `#endif X`, and the active code after an FS1171, both come with F#'s state. What's left is a carriage return without a line feed in ordinary code.

## Tests

- **`we_find_the_same_directives_as_fcs_in_an_inactive_branch`:** 17,600 sources, one and two `#if`s deep. The verdict, the tokens and the errors' places are F#'s, but for the unclosed `#if` above.
- **`we_find_the_same_declarations_as_fcs_after_a_bad_directive`:** seven broken files, now with findings 1 and 2. We find the same top-level `let`s as F#, no fewer and no more.
- **`directive_run_grid`'s list:** 207 lines go, and 257 list fewer differences. **Seven list one more:** a second `#else #if U`. F# fails at that `#else`, and then reads the ` #if U` after it as another `#if` (#1335).
- **`bare_elif_is_not_gated`** wanted an error for a bare `#elif` in an inactive branch, where F# has none. It asks F# now.

## The independent search

A fresh subagent got the code and the claim, and was told to look at what comes after an error. It compared the two state machines by reading, and then F#'s tokens with ours over about 410,000 sources. Those include every sequence of up to five of twelve lines, with a `let` after each line to show whether the code is active.

- **Valid files newly rejected:** none, over about 131,000 sources (about 5,500 of them valid). In 32,000 more, our lexer never reported an error in a file that F# accepts.
- **Our state after an error is F#'s,** but for one kind that `main` has too: a condition with a mistake after a `!`. F# reads the broken part as a symbol that isn't defined, so `#if !(` is true. We read any broken condition as false. In `#if !(\nlet a = 1\n#else\nlet b = 1\n#endif\n`, F# keeps `a` and we keep `b`. I left that alone. It has no issue that I know of.
- **The FS1171 error's place:** no difference beyond #2106 and #1335.
- **One small file without a carriage return loses a declaration:**

  ```fsharp
  #if !U
  #else U
      let x2 = 1
  #endif
  let last = 1
  ```

  F# keeps both, and `main` keeps `last`. We now read `x2`, as F# does, and then lose both. That is #2275 again: `main` rejects the valid file `    let x2 = 1\nlet last = 1\n` for the same reason. With #2275's change on top, both files are right and nothing is lost. It takes a first declaration that is indented. With `let a = 1` before it, nothing is lost.
- **Broken files like the ones people write** (`#endif U`, `#else;;`, `#endif (* U *)`): 11,792, and none loses anything. In about 88,000 stranger ones without a carriage return, 19 lose one.
- **No panic,** and no other crate that relied on the old range or on an entry for each nested `#if`. It read those crates and didn't run them. I ran the tests of `borzoi`.

## Collision with #1335

`claude/else-endif-outcomes-1335` changes the same functions, and conflicts with this branch and with `main` alone in the same three files. It's now smaller than it looks: this branch has the inactive side, going back to active code after extra text, and the place of the FS1171. What #1335 still has to add is in active code: the text glued to `#else` and `#endif`, and reading on after a directive that is itself an error.

## Checks

On this code, at `main` d38521197:

- `cargo fmt --check`; clippy over the workspace, and for `borzoi-cst`'s library alone; the docs of `borzoi-cst`
- `borzoi-cst`: 1,374 unit tests, all 4,344 integration tests, and every sweep in `tools/ci/corpus-sweeps.sh cst`. No other manifest moves
- `borzoi`: all 2,094 tests. `borzoi-generator`, `borzoi-print` and `borzoi-oracle-harness`: 374 tests

Then I rebased over two commits that change only test tooling, and reran `fmt`, the directive tests and `borzoi-oracle-harness` (309 tests).

## What I didn't check

- The whole-project gate (`project-corpus-gate.sh`), the tests of `borzoi-sema`, and anything on macOS.
