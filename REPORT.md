# #2468: one byte that isn't UTF-8 left a whole project without answers

**Commit:** `d502e1b` on `claude/stray-bytes-in-comments-2468`, one commit on `origin/main` at 8147280.
Codex's fifth round had no findings on it. **The two issues to file are under "Issues to file".**

This is the one restart that the rules allow. It restarts `claude/sources-not-in-utf-8-2468`, kept as
`claude/parked-sources-not-in-utf-8-2468`, which took three rounds.

## For the pull request

> Deedle (at `eaa64bd`) goes from no answers to 24,858 that agree with F#, and 5 that don't, for other
> reasons. `VirtualVector.fs` has one dash from an old editor in a comment, and that left the whole project unread.

## Codex's fourth round

**A file is declined if one of its comments has a marker that older compilers take for code:** `(*F#`,
`(*IF-FSHARP`, `(*IF-CAML*)` or `(*IF-OCAML*)`, wherever it stands in the comment. The ends of these mean
nothing without a start, so they needn't be looked for. Each has its rows in the table.

**I read the versions of `lex.fsl` against each other, as you asked, and there were two more rules.** A file
with either is declined. All other differences need a `#` in code or an interpolated string, or end at the
same place.

- **`"""x"""B`:** older lexers end it before its `B`, and SDK 8's do that to `'\x41'B` too. That `B` is then
  a name, which can take in what starts a character or a comment, as in `"""x"""B'"'`.
- **`...`:** they have no such token, and the last dot can start an operator, as in `a....()<-// ~`, where the
  `//` is then no comment. I missed this one; a fresh subagent found it before I pushed.

**The older compilers now judge it themselves.** `no_stray_byte_is_in_a_token_of_an_older_compiler` has each
SDK's `fsc` in the devshell (10.0.112 and 10.0.401) print its tokens for 1,500 generated files, and it
fails if none of them is an old one. The generator draws runs of random punctuation now too, as it only had
pieces that I'd thought of. The test of names after comments runs on each of them as well.

## Deedle

I could read it after all, at `eaa64bd`. Its `VirtualVector.fs` has one odd byte, 0x97 on line 574, and
nothing that has it declined. After a restore, I ran `resolve_real_project_diff` on `Deedle.fsproj`:

- **It has answers now**, and 24,858 uses are what F# says. `main` refuses the project.
- **5 uses differ from F#'s**, so the comparison itself fails. None is this change's doing: with a
  plain dash in place of the byte, all the answers are the same. They're all still there on `main` at
  6688e48, with #2185 and #2188 in. I cut each down to a few lines:
  - `TextConversions.fs` line 77 is **#2172**: the last argument of a pattern from an `AutoOpen` module.
  - `StructuralInference.fs` line 125 is **#2156**: a pattern whose body is a `function`.
  - `Common.fs` line 1637, `new obj()`, is #2545.
  - `Common.fs` line 180, twice: with `type Two = class end` and `type Two<'T> = { Value: 'T }`, F#'s tool
    says that `Two<'T>` is the first. That looks like the tool's mistake.

The F# tool needed two words added to a comment in `Http.fs`, in my clone only.

## What it claims

- An F# source that isn't UTF-8 is read if every odd byte stands alone (one U+FFFD each) and all of them are
  in comments. Then the code is the same, and in the same place, whatever `--codepage` the build passes.
- Any other source that isn't UTF-8 stays unreadable, as on `main`. Valid UTF-8, project files, and what
  MSBuild's reads record are as on `main` too.

It's one function, `disk_text::with_stray_bytes`, called once, in `DiskCache::read`. The language version
only changes how `$$"""` is read, and a file with one is declined, so the check needn't ask for it.

## What it doesn't claim

- Valid UTF-8 under another code page, UTF-16 and UTF-32, as you said.
- A library built from such a source still isn't seen as out of date (#1473).

## How we know

- `names_are_where_the_compiler_has_them_under_every_code_page`: twelve rows of comments, each with every byte
  from 0x80 to 0xFF and over 100 runs of odd bytes. The name after each is where `fsc` has it, with no code
  page, under 65001, 28591 and 20127, and at F# 8 and preview, by each SDK's compiler. Under 1200, 1201,
  12000 and 12001 `fsc` rejects every one of these files, unless it has UTF-8's mark, and then the names match there too.
- `no_stray_byte_is_in_one_of_the_compilers_tokens`: 1,500 generated files that we read, with U+FFFD, `é`,
  U+0085 or `?` for each byte, at F# 7, 8, 9 and latest.
- `no_stray_byte_is_in_a_token_of_an_older_compiler`: the same, by `fsc` of each SDK. A run of 12,000 files
  with odder pieces found nothing in either test, nor with the compilers of SDKs 8.0.131 and 8.0.425.
- `no_mutation_of_a_file_hides_where_its_stray_bytes_are`: the shared mutations of sources.
- `other_files_that_are_not_utf8_stay_unreadable`: a closed table of files that must be declined, the
  subagent's and Codex's cases among them.
- `a_project_with_a_stray_byte_has_answers`: a project's answers come and go with the bytes.

## The fresh subagents

One tried to break this round's version, with all four compilers and 2.9 million generated files. It found the
`...` above and nothing else. It hasn't seen the fix.

Another saw the restart's first version. It found that a directive's line can hide a
quote from us, so that a byte in a name was read. The other things that it found are below. It was wrong
that a lone `\r` ends a line for our layout.

## Issues to file

I ran all four again on `main` at 0426843, against SDK 10.0.401's `fsc`. **Two need an issue**, and two are
covered:

- **`#light` above `module`** is part of #1865: a directive that has its line to itself. That issue doesn't
  say that it's a false error, so this may be worth adding: `#light`, then `module C`, then `let a = 1` is
  valid, and we report the `module` as an unsupported token. The same goes for `#light "on"`.
- **A line directive in mid-line** is #1322. `let a = 1 # 3 "b.fs"` is valid, and we report the `"b.fs"`.

### First text

> cst: valid code: `>|}` ends the code in an interpolated string too early
>
> ```fsharp
> module A
> let y = $"{ {| a = typeof<int>|} }"
> ```
>
> F# 10 accepts this. We report three errors, the first being ``expected `|}` to close the anonymous
> record``. With a space before the `|}`, or outside a string, we read it correctly. `typeof<int>|}.a`, a type
> such as `{| a: list<int>|}` and a `$"""` string fail the same way. `@>|}` and `@@>|}` are fine.
>
> F#'s lexer has one token for these three characters (`GREATER_BAR_RBRACE`, the `">|}"` rule in `lex.fsl`).
> Ours reads the operator `>|` and then a `}`. In `crates/cst/src/lexer/interp.rs`, a `}` outside any `{`
> ends the code, so the rest of it is read as the string's text. `RQuoteBarRBrace` already does for `@>|}`
> what is needed here.
>
> Before F# 10, `fsc` gives FS3350 for a `>|}` ("Support for better anonymous record parsing").
>
> **Done when** we read `>|}` in an interpolated string as F# does, held to FCS over each kind of
> interpolated string and what can come before the `>|}`: a type argument, a type annotation, and
> `list<list<int>>|}`, which F# itself rejects.

### Second text

> cst: a lone carriage return in code is accepted, where F# rejects it
>
> F# takes a `\r` with no `\n` after it for an unexpected character (FS0010), unless it's in a string or a
> comment, or is the character that ends a `//` comment. We take it for the end of a line, and report nothing:
>
> ```
> module A\rlet a = 1\n
> let a =\r    1\n
> let a = 1\r\r\n
> ```
>
> The last is what a tool leaves that turns `\n` into `\r\n` twice. Valid code isn't affected, as far as I
> can tell: the layout pass already counts no line for a lone `\r`, and after a `//` comment F# goes on
> with the code as well.
>
> The rule is `Newline` in `crates/cst/src/lexer/mod.rs` (`\r\n|\n|\r`). F#'s is `'\n' | '\r' '\n'`. #2106 is
> the same for a directive's line, which has its own error, FS1171.
>
> **Done when** we report an error where F# does for a lone `\r`, held to FCS over the places that one can
> be in: between tokens, at the start and the end of a line, and after each kind of comment.

## Checks

On this commit:

- fmt, workspace clippy, strict rustdoc: passed.
- `borzoi`: 1,275 library tests passed, 5 ignored, and 839 integration tests passed, 29 ignored.
- `borzoi-oracle-harness`'s tests, the hostile-input coverage test among them: passed.
- `corpus-sweeps.sh lsp`: every step passed, and no manifest moved.
- `project-corpus-gate.sh`: every step passed.
- Deedle, run again on this commit: 18,401 uses in the project and 6,457 in its references agree with F#,
  and the same five differ.

Before the last rebase, over one commit of `main` in the parser (#2556):

- Undoing each of 24 parts of the change fails at least one test. I ran 21 of them before the fix for `...`.
- The runs of 12,000 files, with the fix.

`crates/msbuild` hasn't changed since the restart's first version. There, its 1,689 library and 467
integration tests, its sweeps, and its featureless clippy and rustdoc passed.
