# Report: #1059, on today's `main` (round-1 findings answered by the new rule)

Commit: **`085d966`** on `claude/glued-suffix-is-one-token-1059`
(force-pushed over `c084979`; `17ef4fa`, pushed minutes before, had two of the search counts wrong in its message). It is one commit on `main` `1880a1e`, which
includes 1323 (`3f5371a`). The author is `Claude <noreply@anthropic.com>`,
and your two credit lines, Opus 5.5 and 5.6, are kept. I cherry-picked it
from your reviewed `4065f4c`, first onto 1323's `d4d3881` and then onto
`1880a1e`. The second pick had no conflicts. The first had conflicts in
`tests/all/main.rs`, `boundaries.tsv` and `tools/cst-grid-base.sh`, which I
resolved by keeping both sides' added lines. `main` is now `c914fea`. I did
not rebase onto it.

## The round-1 findings, under the new rule

- `let x![⏎do ()⏎let z = 1`: with 1323 the grid's `let x![`, `let x#[`,
  `let x!(` and `let x#(` lines lose no declaration that `main` keeps.
- `type A = then![⏎let z = 2` loses `z`. `then!` is now a name, so this is
  `type A = b[` with no `]`, which loses `z` on `main` too. That is the
  unclosed array suffix in a type abbreviation, the fault of
  `claude/unclosed-bracket-in-a-head`. It is the grid's one accepted cell,
  with that comment, in `check_no_worse_than_base`'s list.
- The grid gains eight head lines: `let x![`, `let x#[`, `let x!(`,
  `let x#(`, `type A = then![`, `type A = b![`, `type A = b#[` and
  `type A = b!<`. Its base is regenerated at `1880a1e`. `main` loses five
  of their cells (`b![`, `b#[` and `then![` before `;`/`do ()`), and the
  manifest gains six, the sixth being the accepted cell.

## Random search (closer to F# or further, and nothing F# accepts worse)

There are four seeds (1059, 11, 12, 13), each run with fresh builds of both
trees with the sources touched. Each source was compared on F#, 1323's
`d4d3881`, and this commit cherry-picked onto it.

| Seed | Sources | F# accepts | Verdict = F#, base / branch | Worse | Better |
|---|---|---|---|---|---|
| 1059 | 4050 | 1204 | 3940 / 3997 | 2 | 88 |
| 11 | 4068 | 1239 | 3958 / 4011 | 1 | 79 |
| 12 | 4035 | 1242 | 3917 / 3978 | 1 | 85 |
| 13 | 4158 | 1283 | 4044 / 4100 | 1 | 96 |
| **All** | **16311** | **4968** | **15859 / 16086** | **5** | **348** |

**Nothing F# accepts got worse**, in verdict, tree or declarations.

The 5 worse cases are all broken code that loses a declaration. Twins on
the base show each is a gap `d4d3881` already has, for the same source with
the suffix spelled as a plain name:

| Smallest source | Twin that loses it on the base | Issue |
|---|---|---|
| `type T() =⏎    member _.M# = 1    member _.N = ⏎2` (F# keeps `Expr@48`) | `_.M`, `_.Mx`, `_.M x` | needs one (a same-line second member) |
| `⏎[<Fooand!use! >]⏎type Bar = class end` (F# keeps the attribute list) | `[<Foox use! >]`, `[<Foo and! use! >]` | needs one, possibly #648 |
| `let f inp = if inp = 3 then# light&x else &y`, in a module (the next `let` leaves the module) | `thenx light` | needs one |
| `module M =⏎    let x!=  1⏎    }"#nowarn "9"⏎    let y = 2` | `let x=  1` | needs one |
| a nested `module!!ABC =` (corpus `ToplevelNamespace.fs`) | `modulex!ABC`, `xABC`, `x!ABC` | needs one |

The 348 better cases are 227 verdicts fixed and 121 declarations kept. The
smallest are `let a = x!ylet= 2` (verdict) and `let#endif a = x!y⏎let b = 2`
(a declaration).

## Checks on the tree of `085d966`

The checks ran on `17ef4fa`'s tree. `085d966` differs from it only in the
message. All through `nix develop --command`, with tests under `setpriv`
and a separate `CARGO_TARGET_DIR`. The build and test runs used
`CARGO_PROFILE_{DEV,TEST}_DEBUG=0`, to fit the container's memory.

| Command | Result |
|---|---|
| `bash tools/cst-grid-base.sh 1880a1e` | ok; only the glued grid's base changed (its revision line), other bases restored |
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | ok |
| `cargo doc` for `-p borzoi-cst -p borzoi-oracle-harness`, all features, and featureless `-p borzoi-cst` (`-D warnings`, private items) | ok |
| `cargo test -p borzoi-cst` | lib 1372 passed; `all` 4221 passed, 73 ignored |
| `cargo test -p borzoi-oracle-harness` | 262 passed, 4 ignored, and its other targets |
| `cargo test -p borzoi --test all fsharp_name_lexes_back::` | 7 passed |
| `cargo test -p borzoi-print` | 55; 5 passed, 2 ignored |
| `cargo test -p borzoi-sema` | lib 370 passed; `all` 1925 passed, 40 ignored |
| `bash tools/ci/corpus-sweeps.sh cst sema` | ok; parser corpus 6769 files, 5965 match, manifests unchanged |

The first run of `cargo test -p borzoi-cst` failed to compile:
`thread_allocated_bytes` was "not found". The grid-base script had built
`main`'s oracle harness in the same target directory after I had touched
the sources, so cargo linked the stale rlib. I touched the sources again
and reran, and it passed. The code was not at fault.

**Mutations** were not rerun on this head. The product change is the same
diff as `c084979`'s, whose three mutations are in the section below, all
caught.

---

# Report: #1059 (an identifier with a glued `!` or `#` is one token)

Commit: `c084979` on `claude/glued-suffix-is-one-token-1059`. It is one commit on
`origin/main` `57b1297`, standing alone (`main` is now `9f8a24a`; as you said, I did not rebase, and a trial rebase onto `73edd2c` applied without conflict): as you asked, it no longer sits on
1346. It is the overnight `03892f462` with conflicts resolved, plus the frame
fix, new tests and a recovery grid. The message is new and ends with
`Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. The author is
`Claude <noreply@anthropic.com>`. It replaces `1380422` (force-pushed), which
was on the old 1346.

It does not touch `lexer/numeric.rs`, so it stays out of 1488's way.

## Moving it off 1346

I cherry-picked `1380422` onto `main`. Two conflicts, both where 1346 had
changed the same lines:

- `parser/mod.rs`, `lexical_diagnostics`: I kept `main`'s names (FS1156,
  `malformed_numeric_diagnostics`/`malformed_numeric_errors`) and added
  1059's identifier-suffix list, so the function returns six lists: tab,
  identifier suffix, reserved word, operator character, colon directive,
  malformed numeric.
- `tools/cst-grid-base.sh`: `main`'s `parser_diff_brace_field_equals_grid::`
  line plus this grid's line, without 1346's.

I regenerated `glued_suffix_recovery_grid.base.txt` from `57b1297`. Only its
revision line changed: `main`'s parser loses the same 14 declarations.

## Does the overnight argument still hold on today's `main`?

Yes. `lex.fsl` still has `ident '!'` and `ident '#'` (FS1141 over the whole
lexeme), with `let!`/`use!` as `BINDER` and the fixed `do!`, `yield!`,
`return!`, `match!`, `and!` and `while!` winning the length tie. `pplex.fsl`
has no such rules. On `main`, `let x = a!p` still parses cleanly as `a (!p)`,
which FCS rejects, and the prefix-operator grid's manifest pinned 27 such
cells as `fcs-rejects(FS1141) we-accept-another-tree`.

## Conflicts with the overnight commit (from the earlier port, still true)

- `crates/cst/src/lexer/numeric.rs`: `main` has rewritten this file. I took
  `main`'s version. The one overnight edit there, the identifier-class test
  `x{c}x`, belongs in `lexer/ident.rs` on `main`, and I made it there.
- `crates/cst/tests/all/main.rs`: I added only
  `mod parser_diff_glued_ident_suffix_grid;`. The overnight branch also had
  `glued_brack_pat_grid`, which belongs to another ticket.
- `parser_diff_prefix_operator_grid.rs`: I kept `main`'s list of known gaps,
  less the FS1141/#1059 bullet this change closes.
- `boundaries.tsv`: I added only the `glued_ident_suffix` row.
- `parser/tests/reserved_idents.rs`: I appended only the new test
  `a_glued_suffix_is_part_of_the_identifier_and_reports_fs1141`.

## Which places treated the old token specially?

`foo!` used to be `foo` then `!`, and `foo#` was `foo` then `#`. These are the
places that relied on that:

- **The directive driver's `ident_end` guard.** It stopped a `#` glued to an
  identifier from starting a mid-line `#nowarn`. Every `#` token now starts an
  FCS lexeme, so the guard is gone. In its place is `split_after_hash`, which
  gives the suffix back after a `#` whose rule takes the glued letters
  (`#ifdef!`).
- **`leading_ident`**, which reads identifiers in `#if` conditions. It is
  unchanged, because `pplex.fsl` has no suffix rules. Its unit tests now
  compare it with the lexer's identifier less the one glued character.
- **The LSP's `fsharp_name_lexes_back` oracle.** It reads an identifier token
  ending in `!` or `#` as no identifier (overnight change, kept).
- **`semantic_tokens`' raw lex.** Outside the claim, as the overnight run
  noted: it colours tokens and makes no FCS claim.
- **The parser's uses of `Token::Hash` and of an `Ident` followed by `!`.** It
  now sees FCS's tokens, and the grid holds every combination to FCS.
- **Exact-text comparisons against keywords or operator names.** `foo!`
  matches none of them, so none needed a change. FS0046 is the exception: it
  looks the word up without the `!`.

## Finding [P2]: cloning the interpolation frames

**Real.** `invalidate_lexer()` cloned the frame stack (`snapshot_frames`) on
every split, so N nested fills and N `#ifx!` cost O(N²).

**Fix.** `LexerState`'s interpolation state is moved out of the discarded
lexer (`into_frames(self)`), not copied.

**Held by a count, not a timing.** The new unit test
`discarding_the_lexer_does_not_copy_the_fill_frames` (in `directives/driver.rs`)
lexes `let s = ` + `$"{` × n + `#ifx! ` × n + `}"` × n. It counts the bytes
the lexing thread allocates at n = 500 and n = 1000, and requires the larger
to be under three times the smaller. Measured: 12,544 → 24,832 bytes (×1.98).
With the clone put back: 6,012,544 → 24,024,832 (×4.0), and the test fails.
For this:

- `borzoi_oracle_harness::alloc_limit` counts the bytes each thread asks for
  (`thread_allocated_bytes()`); `realloc` counts the bytes it grows by.
- The counting allocator is now the cst unit-test binary's global allocator
  (`#[cfg(test)]` in `lib.rs`).

A per-thread count keeps the test meaningful while other tests run beside it.

The finding also asks to cover the nesting dimension in the hostile-input
tests. I did not add a dimension to `borzoi_oracle_harness::hostile`. The
brief asked for a count of work, and the count test holds exactly this input
family. A hostile "deep fill nesting" dimension would make every source
generator owe it. That is a wider change than this ticket, and it would
want your decision.

The 1322 finding is the same clone. It is fixed here, and the 1322 port will
only need its own count test.

## Draft PR 1343's round-2 findings

1059 replaces draft PR 1343, which I left alone. Its open round-2 findings, on
this version:

- **`x²abc#nowarn "40"`.** `²` is not an F# identifier character (`main`'s
  identifier class is exact over the BMP), so `abc#` after it is a fresh
  identifier with a glued `#` (FS1141), not a mid-line `#nowarn`. We give the
  same tokens, verdict and diagnostics as FCS. The new grid
  `diff_glued_suffix_after_a_non_identifier_char` draws this class:
  - a character FCS's identifier does not take (`²`, `𝐀` U+1D400, `𝟏`
    U+1D7CF, `©`);
  - with and without an identifier before it;
  - × identifier (the samples, `abc`, `nowarn`, `break`, none);
  - × suffix (`!`, `#`, none);
  - × following text (none, ` b`, `nowarn "40"`).

  Each cell is graded from after the character, where FCS's own lex error
  ends. All agree with FCS.
- **A supplementary-plane letter before `!` (`𝐀!`).** The same grid draws
  `𝐀` and `𝟏` before every identifier and suffix, `!` and none included.
  FCS's identifier class is BMP only, so neither starts or continues an
  identifier. We give FCS's tokens, verdict and diagnostics from after the
  character.
- **`1'foo!`** (and `1break#`). `1'` is now in the grid's glued predecessors
  (`PRECEDING`), so `1'foo!`, `1'break#` and the rest are graded against FCS.
  `1break#` was already among the `PRECEDING` × reserved-word cells. All agree.

## Recovery check

`glued_suffixes_keep_the_declarations_around_them` takes seven tails:

- `a!p`
- `foo# b`
- `break! x`
- `if! 1`
- `f x! (1)`
- `abc#nowarn "40"`
- `seq { yield! s }`

Each is taken whole and cut short at each character after `let x = `. Every
such line goes in four contexts:

- between `let a = 0` and `let z = 2`;
- first in the file, before a `;` line and `let z = 2`;
- after `let a = 0`, before a `;` line and `do ()`;
- first in the file, before `do ()` and `let z = 2`. The grid grades every
declaration, the first included, and leaves out the header unit. A source FCS
accepts is held to FCS's verdict and tree. On the rest, a declaration FCS
keeps that we lose is pinned in `glued_suffix_recovery_grid.txt` (14 lines).
Every pinned line must also be in `glued_suffix_recovery_grid.base.txt`,
which `tools/cst-grid-base.sh` makes from `main`'s parser. That script now
lists this grid.

**The 14 losses** are all #2094: an unclosed `(` or `{` before the `do ()`
line (`f x! (1`, `seq { yield! s`, `seq { y…`). The base from `main`
(`57b1297`) has the same 14, so this change loses none that `main` keeps. None
are #2091, #2095 or #2096.

## Commands and results

All on `c084979`, with `nix develop --command` (tests also under
`setpriv --bounding-set=-dac_override,-dac_read_search`). Every one exited 0.

| Command | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | ok |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst` | ok |
| the same without `--all-features` (featureless) | ok |
| `cargo test -p borzoi-cst` | lib 1354 passed; `all` 4188 passed, 72 ignored |
| `cargo test -p borzoi-oracle-harness` | 257 passed, 4 ignored, and its other targets (7, 15, 5, 1) |
| `cargo test -p borzoi-print` | 55 passed; 5 passed, 2 ignored |
| `cargo test -p borzoi-sema` | lib 370 passed; `all` 1924 passed, 40 ignored |
| `cargo test -p borzoi --test all fsharp_name_lexes_back::` | 7 passed |
| `bash tools/ci/corpus-sweeps.sh cst sema` | every step ok; the parser corpus differential is 6769 files, 5964 match, 0 panics, unchanged from the manifest |

The harness suite runs because this commit touches `alloc_limit.rs` and
`crates/oracle-harness/src/hostile/boundaries.tsv`.

## Mutations

Each undone on a copy, then restored (the tree was clean afterwards).

| Mutation | Caught by |
|---|---|
| `split_after_hash` always returns `None` (the suffix is never split off mid-line) | `directives::driver::tests::mid_line_warn_directive_takes_the_line_and_errs`; grid `diff_glued_suffix_after_glued_token` |
| the identifier regex without its `[!#]?` suffix | lib `a_glued_suffix_is_part_of_the_identifier` and `mid_line_warn_directive_takes_the_line_and_errs`; grid tests `diff_glued_suffix_every_identifier`, `_after_a_non_identifier_char`, `_after_glued_token`, `_neighbours` |
| clone the fill frames when the lexer is discarded (the frame finding) | `discarding_the_lexer_does_not_copy_the_fill_frames` ("doubling the depth took the bytes allocated from 6012544 to 24024832"); the grid passes, as expected |

## What I did not check

- `cargo test -p borzoi` beyond the `fsharp_name_lexes_back::` group (the
  brief asks for the whole LSP suite on the last branch only).
- `semantic_tokens`' own lex (outside the claim, above).
- `tools/ci/project-corpus-gate.sh`.
- macOS. Every manifest here was generated on Linux.

## Notes for a reviewer

- The counting allocator becomes the cst unit tests' global allocator. That
  costs a thread-local add per allocation in that test binary only; the
  library and the integration tests are unchanged.
- `prefix_operator_grid.txt`: 27 cells move from
  `fcs-rejects(FS1141) we-accept-another-tree` to both rejecting (23 with
  FS1141 alone, 3 with FS1141 and FS3563, 1 with FS0599 and FS1141), e.g.
  `a!p`, `a!+p`, `a!.p`. Each is a source FCS rejects and we used to accept.
- No hostile dimension was added (see the frame finding).
