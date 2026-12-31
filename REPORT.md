# #2106: report FS1171 for a directive that ends in a lone carriage return

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for review.** Branch `claude/lone-cr-directive-2106`, one commit, `f3d37bf44`, on `main` at `a8db99dea`.

## What changes

F# rejects this file, and `main` accepts it:

```
#if !U\rlet a = 1\n#endif\n
```

F# wants a newline or the end of the file after a directive. A carriage return without a line feed is neither. We now report the error at the carriage return, as F# does. I asked F# about each directive:

| directive | F# at the carriage return | now |
|---|---|---|
| `#if`, `#elif`, `#else`, `#endif`, in active and inactive code | FS1171 | the same |
| `#nowarn`, `#warnon`, in active code, also after code on the same line | FS1171 | the same |
| `#nowarn`, `#warnon`, in inactive code | nothing | nothing |
| `#line`, `#light`, `#r`, `#I`, `#load`, `#help` | error 10 | nothing (see below) |

F# doesn't report FS1171 if the directive already has an error that stops it reading the line: `#if` or `#elif` with no space after it, extra text after `#else` or `#endif`, an `#endif`, `#else` or `#elif` with no `#if`, or an `#else` or `#elif` after an `#else`. Neither do we.

The change is in `crates/cst/src/directives/driver.rs`, in two parts:

1. **The error itself.**
2. **In an inactive branch, we now skip a directive that comes after a lone carriage return,** as F# does. We used to apply it, so we could take inactive code for active code, and then report the new error in a valid file. This is more than an error in the directive's own code, which is what you asked for. It's one condition, and without it the change rejects valid files.

## Tests

- **New: `a_directive_that_ends_in_a_lone_carriage_return_is_an_error`.** 30 directives, well-formed and malformed, in 15 places and with six line ends, and `#nowarn` and `#warnon` after code: 2,712 sources. We report the error exactly where F# does, and nowhere else. With `main`'s code, 495 are wrong.
- **`directive_run_grid`'s list:** ten lines go, and 27 list fewer differences. Two of these 37 files are ones that `main` wrongly accepts. The line that #2275's review asked about is one of the ten: `main` rejects that file for another reason, and #2275 takes that reason away.
- **One unit test covers less.** `check_no_errors_on_balanced_sources` turns every line end of a balanced file into a lone carriage return, and says that there's no error. F# does report errors in those files, so the check now leaves them out. The other checks still run on them, against a reference that follows F#'s rule.

## The search for wrong answers

One subagent got the code and the issue, without my reasoning. It wrote its own generator and ran about 275,000 sources through F#, `main` and the commit. It found two real faults, and both are fixed:

- **Valid files that we newly rejected,** 82 of them. The smallest: `#if U\na\r#else\n#nowarn 1\ra\n#endif\n`. I had already met one case and fixed only that. The second part above is the fix for the cause.
- **Errors out of order:** in `let a = 1 #nowarn "1"\rlet b = 2`, we listed the later error first.

It found no new panic, and no consumer of these errors that goes wrong.

**I ran its search again on the corrected commit,** with new seeds: 224,738 sources.

| F# | `main` | now | sources |
|---|---|---|---|
| accepts | rejects | **accepts** | 2,120 |
| accepts | accepts | **rejects** | 12 |
| rejects | accepts | **rejects** | 23,050 |
| rejects | rejects | **accepts** | 149 |

- **The 12 valid files that we newly reject** all have text glued to an `#else` or `#endif` in an inactive branch, such as `#endif!`. F# skips those as text, and we read them as directives. So `main` rejects even `#if U\n#endif!\n#endif\n`. In these 12, two of `main`'s mistakes cancelled out, and I've fixed one of them. The smallest is `#if U\n"""\r#if !U\r\r\n#endif!\n#else\n\n#endif\n`.
- **The 149 invalid files that we newly accept:** in 134 of them, `main` has no error at the place of F#'s first. In the other 15 it has one, but a different and wrong one: it says that an `#if` or `#endif` has no partner, as it had applied a directive that F# skips. The commonest kinds are extra text after an `#endif` in a nested inactive branch (`#if U\n#if U\n#endif X\n#endif\n`), and a directive after a lone carriage return in active code (`#if !U\na\r#endif\n`). `main` accepts both of these smaller files. I didn't reduce every one of the 149.

## Overlap with #2440

None. #2440 is already on `main` (#2443), and this branch is on top of it. That change is about which language version the server picks for a project (`crates/lsp/src/sdk_language.rs`), and touches nothing in `borzoi-cst`. The open pull request #1343 also changes `driver.rs`, for a `#` that is glued to an identifier. The two changes are in different functions.

## Found on the way, and not fixed

I found no issue for any of these.

- **F# rejects a lone carriage return in ordinary code,** with error 10: `let a = 1\r`, for example. `main` accepts that file. It's also the reason for error 10 after `#line` and `#r` in the table.
- **Text glued to `#else` or `#endif` in an inactive branch.** `#if U\n#endif!\n#endif\n` is valid, and `main` rejects it. A fix would also clear up the 12 files above.
- **Extra text after `#else` or `#endif` in a nested inactive branch** is FS1171 in F#, and we report nothing.
- **After FS1171, F# reads the next line as active code,** even in an inactive branch. We don't, so we may differ on later errors, and on which code we show as inactive.
- **A directive after other code on its line,** such as `x #if U\r`: F# also reports FS1171 there. Both reject the file.
- **`#: package x\r`:** F# reports FS1171 there too, and we accept it.
- **A panic, on `main` too,** in a build with debug assertions: `let s = $"""{1\n(\n# a\n}"""\n` ("bump_into stamped HASH_TOK onto the layout virtual BlockSep").

## Checks

On this code, at `main` 97e0ca74c:

- `cargo fmt --check`; clippy over the workspace, and for `borzoi-cst`'s library alone; the docs of `borzoi-cst`
- `borzoi-cst`: 1,374 unit tests and all 4,343 integration tests
- `borzoi-oracle-harness`: 307 tests
- every `cst` sweep in `tools/ci/corpus-sweeps.sh`, and no other manifest moves

Then I rebased. `main` had changed nothing in `borzoi-cst`, so I reran only `fmt`, the directive tests and `borzoi-oracle-harness`.

## What I didn't check

- The whole-project gate (`project-corpus-gate.sh`), the tests of `borzoi-sema` and `borzoi`, and anything on macOS.
