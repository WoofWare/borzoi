# #2106: report FS1171 for `#nowarn`, `#warnon` and `#:` too

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Rebuilt, and ready for review.** Branch `claude/lone-cr-directive-2106`, one commit, `e6992d794`. It sits on `claude/directives-after-code-1335` (`e75a4a5ee`), which sits on #2453. You asked for #2453 as the base, but the mid-line branch changes the same lines.

## What it does

F# rejects this file, and `main` accepts it:

```
#nowarn "40"\rlet a = 1\n
```

F# wants a newline after a directive, and a carriage return without a line feed isn't one. #2453 reports that after `#if`, `#elif`, `#else` and `#endif`. This adds the last three: `#nowarn`, `#warnon` and `#:`. The error is at the carriage return, after code on the line too, and only in active code, as in F#.

**With #2453 and this, #2106 is done.** After `#line`, `#light`, `#r` and the like, F# doesn't report FS1171. It reports the carriage return as an unexpected character, as anywhere in code. We accept a lone carriage return in code, and I still know of no issue for that.

## How I know

**The new test,** `we_want_a_newline_after_warning_and_package_directives_as_fcs_does`, compares the places of FS1171 in 2,800 files: ten directives, 14 places and ten line ends. The parent is wrong in 1,490 of the 2,400 that it had at first.

The random test from #2453 now also ends `#nowarn` lines with a carriage return, and puts one after code.

**31,303 more files,** made for this: no valid file changes, and 889 invalid ones go from accepted to rejected.

**Each part undone by itself:**

| undone | what fails |
|---|---|
| the check after `#nowarn` and `#warnon` | the new test and the random test |
| the check after `#:` | the new test |
| no check in `a#:` | the new test |

## The subagent

It had the code and the issue, and compared about 650,000 files, of which F# accepts about 185,000. They cover `.fs`, `.fsi` and `.fsx`, and every language version.

- **No valid file changes in any way.** None of 6,772 real files has a carriage return like this.
- **One wrong error was new, and I fixed it.** F# reads `a#` in `a#:` as one token, so there's no directive. The rule for `#nowarn` knew that already.
- No panic is new, and no error comes out of order.

**It also found these, which I left:**

1. **The server can lose an error.** `let x =⏎#:\r` shows only the carriage return error, and no longer the missing expression. The server drops every parser error that touches one of the preprocessor's (`parser_diagnostics` in `crates/lsp/src/diagnostics.rs`). That filter isn't new, but it now has one more reason to act: 375 of 19,897 random files lose a message. **Worth an issue.**
2. After the carriage return, F# also says that a second directive on that line should come first: `#nowarn 1\r#nowarn 2`. We don't, for any directive. The mid-line report has it.
3. `else\r#nowarn\rif` panics, in this branch and its parent, in a check that only the test feature `walk-reference` turns on. **Worth an issue.**
4. `a!//#:\r` gets an FS1171 that F# doesn't report. We read `!//` as an operator, and F# reads a comment. Both reject the file.
5. After a condition that doesn't parse, F# can read the next line as active code where we skip it (in #2453's report).

## Checks

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,377 pass |
| `borzoi-cst`: all other tests | 4,351 pass, 3 failed |
| the directive tests and those three again | 86 pass |

The first, second and last row are on the pushed commit. The full run was on the version before the fix for `a#:`. Its three failures were my doing: they're memory and stack tests that start a copy of their own program, and I was rebuilding that program at the time ("No such file or directory").

`directive_run_grid`'s manifest doesn't move, and neither does any other.

## Left to CI

- The tests of `borzoi-sema`, the server, the generator and the printer.
- The corpus sweeps, the project gate, and macOS.
