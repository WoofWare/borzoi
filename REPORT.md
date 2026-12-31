# Report: #2452, the parser panics on a `#` line inside an interpolated string

Branch `claude/hash-line-in-interpolated-string-2452`: one commit,
**`96a547f`**, on `origin/main` at `d385211`.

The panic had nothing to do with interpolated strings. On `(`, the parser
decided "inline IL" (`(# "instr" #)`) when the next *raw* token was a `#`.
The raw stream skips the layout tokens that the lex filter inserts, and
when the `#` starts the next line, the lex filter puts a block separator
between `(` and `#`. `parse_inline_il_expr` then bumped `#` while the
filtered cursor sat on that separator. Any expression did it: a `(` at
column 0 followed by a line that starts with `#`.

The fix is at that decision (`expr_atom.rs`, the `(` arm of the atomic
expression dispatch): inline IL now also needs `next_tokens_unbroken(2)`,
the parser's existing check that no layout token stands in front of
tokens a raw look-ahead approved. Otherwise the `(` is an ordinary
parenthesised expression, and we reject the file, as F# does.

Nobody else is working on it: no branch or open pull request mentions
#2452. The two neighbouring branches don't touch this code:
`claude/directive-number-arguments-2152` changes only the argument loop of
`parse_hash_directive` (`decls_binding.rs`), and
`claude/glued-words-in-inactive-branches-2453` isn't on `origin` yet.

## What F# does

FCS (`fcs-dump`, `tools/fcs-dump`) on the issue's file and neighbours:

| file | FCS's filtered tokens after `(` | verdict |
|---|---|---|
| the issue's: `$"""{1`, `(`, `# a`, `}"""` | `OffsideBlockSep`, then `Hash` | rejects: FS0058 (offside) at `(` and `#`, FS0010 at the block separator, FS0583 |
| `let s = (`, `# a`, `)` | `Hash` (no separator: the `(` isn't at column 0) | rejects: FS0058 at `#`, FS0010 at `a` (inline IL wants a string), FS0583 |
| `let s =`, `    (`, `    # "ldnull" : obj #)` | `Hash` | accepts, with warning FS0042 (inline IL is only for FSharp.Core) |

So FCS's own lex filter inserts the same block separator, and its grammar
has no rule for it after `(`: F# never reads such a `#` as inline IL either.
We now reject the issue's file too, without a panic.

## The grid

`crates/cst/tests/all/hash_in_interpolated_string_grid.rs`, with its
manifest `tests/manifests/hash_in_interpolated_string_grid.txt`, and a row
in `boundaries.tsv` (`not-applicable`: a closed grid). I made it a closed
grid rather than a random search, because the space is small enough to
sweep whole, in about 7 s.

Each cell is `let s = <string with a hole>`, where the hole holds `1`, then
an opener, then a `#` line:
- **strings:** `$"…"`, `$@"…"`, `$"""…"""`, `$$"""…"""`, and plain
  parentheses (no string, as a control);
- **openers:** none, `(`, `[`, `[|`, closed after the `#` line or not;
- **payloads:** `#`, `# a`, `#if X`, `#else`, `#endif`, `#light`, `# 1`,
  `# 1 "a.fs"`, `#)`, `#]`, and inline IL `# "ldnull" : obj #`;
- **places:** the `#` on its own line, on its own line indented by two, or
  on the opener's line;
- **margins:** the hole's later lines at column 0 (offside of the `let`) or
  at column 8 (inside it).

No cell may panic (the test asserts that; a panic can't be pinned), and we
must accept a cell exactly when FCS does. The test also requires FCS to
accept some inline-IL cell, so the grid notices if we stop reading inline
IL. The issue's file is also a plain test,
`the_file_of_issue_2452_parses_and_is_rejected`.

| | result |
|---|---|
| on `main` (before the margins and the inline-IL payload were added) | 50 cells panic, all a `(` then a `#` line at column 0, in every kind of string and in plain parentheses; 25 cells we reject and F# accepts |
| with the fix | no panic, no cell we accept and F# rejects; 65 cells we reject and F# accepts, all of the two kinds below, pinned |
| inline IL switched off (`if false && …` on the new guard) | the grid fails: 3 inline-IL cells move to "we reject" |

**What main already gets wrong (pinned, not fixed here):**
- `#light` inside an expression, on its own line or after a token: F#
  accepts, we reject.
- `# 1` or `# 1 "a.fs"` after a token on the same line (`1 # 1`): F#
  accepts, we reject.

## Other raw look-aheads followed by `bump_into`

The same mistake (approve a token through a raw look-ahead, then bump it
while a layout token sits in front) is possible wherever a production
decides on the raw stream. There are about 170 such look-ahead calls and
560 `bump_into` calls in `crates/cst/src/parser`, so I didn't audit them
all by hand. What already guards against the class:
- **A checked helper:** `next_tokens_unbroken(n)` (`cursor.rs`), documented
  for exactly this. 25 call sites use it; the inline-IL dispatch didn't.
- **A run-time check:** `bump_into` panics in a debug build when it would
  stamp a real token onto a layout token, which is how this was found.
- **A systematic sweep:** `layout_perturbation_sweep` breaks lines before
  tokens in the corpus and in the tests' own snippets and reparses, for
  this class. It runs in the `cst` sweeps below. I ran it only on this
  branch, so I don't know whether it would have caught this panic on
  `main`.

A type could rule the class out (a raw look-ahead that returns a token
which can be bumped only after the check), but the raw look-aheads also
serve decisions that never bump (classification, and peering past
swallowed closers), so that would be a larger change than this issue. I
haven't made it.

The subagent (below) read the other `#` sites and found them guarded,
and found two unguarded raw-then-bump sites that it couldn't make panic:
`expr_atom.rs` around line 5210 (the `(` after `type` in inline IL) and
`types.rs:428` (the `?` before a parameter label, which
`peek_is_signature_parameter` checks first).

**#2231** is a different line (`Virtual::Let` in `expr_atom.rs`), so I
left it.

## The independent review

A fresh subagent got the issue and the commit, but not my reasoning, and
was asked to find wrong answers.

**What it tried:**
- A layout grid of 32,058 files: 9 brackets (`(`, `[`, `[|`, `{`,
  `begin`, `<@`, `f(`, `x.(`, …) on their own line, then 13 `#` lines on
  the next, at several columns, in 10 contexts (`let`, `do`, a `match` arm,
  `async {`, a member, a nested module, the top level, a list, two kinds
  of string hole). On the parent commit 80 files panic; on this commit
  they are rejected, as F# rejects them, and no other verdict changed.
- 26,200 more files at every language version from 4.6 to Preview, as
  `.fs` and `.fsi`, and 169,152 files made by putting two line breaks into
  about 130 one-line snippets: no panic.

**What it found:**
- **The grid would pass with inline IL switched off**, as no payload held
  an IL string. *Fixed:* added the inline-IL payload and the column-8
  margin (with the hole's lines at column 0, every inline-IL cell is
  offside and F# rejects it), and the test
  requires an accepted inline-IL cell. Switching inline IL off now fails
  the grid.
- **A panic could be pinned in the manifest** with
  `BORZOI_UPDATE_MANIFESTS=1`. *Fixed:* the test asserts no panic.
- **(Nit) Our side parses at Preview, FCS at its default version.** *Left.*
- **Disagreements that already exist on `main`** (not changed here):
  `type T = (# "int32" #)` and inline IL with an invalid instruction or
  with `type ('T)`: we accept, F# rejects (FS0042 as an error in a type
  definition, FS0371, and FS0010).

## Commands and results

All under `nix develop --command`. Tests run under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| command | result |
|---|---|
| `cargo fmt --all` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` (featureless) | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-cst --no-deps --document-private-items`, and with `--all-features` | clean |
| `cargo test -p borzoi-cst` | library 1374; `all` 4341 passed, 3 failed, 79 ignored. The 3 (`print_roundtrip::wire::bounds::*` twice, `syntax_wire::bounds::*`) failed with "could not spawn the child: No such file or directory": they re-run the test binary, which I rebuilt during the run. Rerun alone (`--test all bounds::`): 7 passed. |
| `cargo test -p borzoi-sema` | library 374; `all` 1930 (40 ignored) |
| `cargo test -p borzoi-oracle-harness --lib hostile::` (the table) | 89 passed |
| `bash tools/ci/corpus-sweeps.sh cst` | all 13 steps pass |
