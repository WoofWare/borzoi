# Report: 1346a, a `#` directive reads its arguments as F#'s grammar gives them (part of #2152), round 2

Commit: `998418e` on `claude/directive-arguments-1346a`. It is one commit
on `origin/main` `55629dd`. I wrote and checked it on `a6b183f`, then
rebased it onto `55629dd` without conflict (see the results below). It starts from your copy (`f0ede05`, the parent
of `refs/reviews/claude/directive-arguments-1346a/1`), whose tree is the
same as my round-1 commit `b71af26`. The author is
`Claude <noreply@anthropic.com>`, and both credit lines are kept. The
message is rewritten for the narrower claim and says "part of #2152". It
replaces `b71af26` (force-pushed).

## What changed, by finding

You asked me to take the declaration loop out of this change and keep the
argument rule. `crates/cst/src/parser/decls.rs` is now byte-for-byte
`main`'s: `after_directive` is gone.

**1. `#light⏎  do ()`, and `#light "on" (+)`.** Gone with the guard. A
directive whose name is `light` or `indent`, glued to the `#`, is read as
`main` reads it (`parse_hash_directive_args_lexer_consumed`): strings,
integer literals, identifiers and source identifiers, as single tokens.
That is what FCS's lexer consumes (`lex.fsl:1002-1011`). `# light`, with a
space, reaches FCS's parser, so it gets the argument rule.

FCS accepts `#light⏎  do ()` and `#light "on" (+)` only when nothing
follows. With the grid's `let x = 0` on the next line, FCS rejects both
(FS0010 at the `let`). So the grid can't hold these two, and a new test,
`lexer_consumed_directives_leave_their_line_to_the_declarations`, holds
them to FCS's verdict, diagnostics and tree, along with `#light⏎  (+)` and
`#light⏎let x = 1`. I dropped one case from it: `#indent "on"⏎  do ()`.
There our tree keeps a `HashDirective indent ["on"]` that FCS's lacks, the
same on `main`. The normaliser drops `#light` and not `#indent`. That is
outside this change and wants an issue.

**2 and 3. `#foo A.B(1)`, `#foo A.B[1]`, `#foo A.B let x = 1 in x`,
`#foo 1l [<A>] ()`.** All four come from one cause. The new reading takes
more than `main`'s, and what `main` left behind was an error that rejected
the line. Your suggested rule (a path followed by a glued `(` or `[` is not
an argument) fixes the first two. It leaves the other two accepted, and
your claim forbids that. So I used one condition for all of them, in the
argument loop (`parse_hash_directive_args`):

> Where this reading differs from `main`'s, the line must end after the
> arguments: the next token must start a line no further right than the
> `#`, or be a `;` or `;;` that ends the line. Otherwise the rest of the
> line is an error, and its tokens are bumped as `ERROR` up to that line,
> as the declaration loop reads a row after an error.

"Differs" covers five things:

- a path past its first segment;
- an operator name;
- an `l`-suffixed `INT32`;
- the bad max `2147483648`, which `main` took as a constant with a range
  error;
- a byte string, which is now an error in the argument position. Not taking
  it, as round 1 did, left `"s"B A.B` to the loop as an expression: newly
  accepted.

The grid found the last two and the `;`/`;;` case. Reading the rest of the
line as debris, rather than reporting one error and leaving it to the loop,
is what keeps the next line. A single error lost the next `let` in 17
cells where `main` kept it.

`#foo A.B` with an indented `1` on the next line is FCS's
`[LongIdent A.B; Int32 1]`. Our argument loop reads it the same way (the
filtered stream has no line-end virtual there), and it now matches FCS
exactly. On `main` it diverged.

**4. `kept` must be a `let`.** It now requires `u.key.kind == "Let"`.

## The claim, and how the grid holds it

"A `#` directive reads its arguments as FCS does", for sources FCS
accepts, and no source `main` rejects becomes accepted.

- **Positions.** Seven: the round-1 five, plus `#foo N(1)` and `#foo N[1]`
  for every argument. That gives `A.B(1)`, `A.B[1]`, `1l(1)` and the rest.
  A source FCS accepts must match exactly: verdict, diagnostics (span and
  severity) and tree. No exceptions.
- **Followers.** Ten heads:
  - `#foo`, `#foo "hi"`, `#foo A.B`, `#foo 1l`, `#foo (+)`;
  - `#light`, `#light "on"`, `#indent`, `#indent "off"`, `# light`.

  Each is followed by:
  - nothing;
  - the 13 definitions;
  - `let y = 1 in y`, `[<A>] ()`, ` (1)`, `(1)` glued, `1 + 2` and `(+)`
    on its line;
  - an indented `do ()`, `let y = 1` or `1` on the next line;
  - `(*⏎*) let y = 1 in y`, a comment that ends on the next line.

  What follows the arguments is the declaration loop's question, so where
  FCS accepts these, they are held to `main`, not to FCS. This includes
  the round-1 definition cells.
- **Held to `main`.** The manifest (`hash_directive_args_grid.txt`) pins
  three kinds of cell:
  - (a) accepts what FCS rejects;
  - (b) FCS rejects, and we lose the next line's `let`;
  - (c) a follower cell that differs from a source FCS accepts.

  Each line must be in the base from `main` at `a6b183f`
  (`tools/cst-grid-base.sh`). New lines fail the test, and so do stale
  accepted entries. There is no accepted list now: round 1's five accepted
  regressions (`#foo A.B &&` and the like) keep their next line again,
  because the rest of the line is debris.

1580 distinct cells.

| | ours | `main` (base) |
|---|---|---|
| (a) accepts what FCS rejects | 323 | 353 |
| (b) loses the next `let` | 99 | 108 |
| (c) a follower differs from FCS | 58 | 64 |
| total | 480 | 525 |

Every one of our 480 lines is in the base. The 45 lines that are gone:

- byte strings (`#foo "s"B`, `"hi" "s"B`, `@"s"B …`): (a) to rejected;
- `#foo 1l(1)`, `0x1l[1]`, `(+)(1)`, `(|A|_|)[1]` and the like: (a) to
  rejected;
- `#foo A.B` before `(`, `[`, `[|`, `[<`, `{`, `{|`, `<@`, `<@@` or
  `begin`: (b) to kept;
- `#foo A.B⏎  1` and `# light (+)`: (c) to exact.

**What (a) still holds, as on `main`:**

- `#foo 1L "hi"`, `1u`, `1y`, `1UL`, `1.0f`;
- interpolated strings (`#foo $"s"`). `Token::InterpString` is not
  `STRING`, so the arguments stop there, as in FCS;
- expressions and definitions after `#light`/`#indent`/`# light` followed
  by a declaration.

In all of these the arguments have ended. What is accepted is an expression
the declaration loop reads after the directive, with no separator, which
FCS's `moduleDefns` does not allow. That is the question you are passing to
the loop's rewrite (`claude/valid-code-module-decls`). For the numbers,
1346 adds the condition you suggested. These cells are the rest of #2152.

## Round 2 mutations

Each was put into the committed code and run against the directive groups
(`--test all -- parser_diff_hash_directive`), then taken out with
`git checkout`. Every one fails, and every failure is in the args grid
(15 of the 16 directive tests pass each time).

| Mutation | Result |
|---|---|
| no debris check after the arguments (the old reading's followers) | fails |
| a byte string taken as an argument again | fails |
| `#light`/`#indent` given the argument rule | fails |
| `;`/`;;` at the line end not counted as its end | fails: `#foo A.B ;` and `#foo A.B ;;` diverge from FCS |
| the column condition dropped (any later line ends it) | fails |
| the bad max not counted as differing from `main` | fails |

The round-1 mutations were to the argument arms, which are unchanged; I
did not rerun them.

## Round 2 commands and results

All checks ran under `nix develop --command`, with tests under `setpriv
--bounding-set=-dac_override,-dac_read_search`, on `5de3b22` (the same
commit on `a6b183f`):

| Command | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst` | ok |
| the same, featureless | ok |
| `cargo test -p borzoi-cst` | ok: 1343 unit, 4171 integration (70 ignored) |
| `cargo test -p borzoi-oracle-harness` (boundaries row) | ok: 257 |
| `cargo test -p borzoi-print` | ok: 55 + 5 |
| `cargo test -p borzoi-sema` | ok: 370 + 1923 (40 ignored) |
| `bash tools/ci/corpus-sweeps.sh cst sema` | ok, every step |

After the rebase onto `55629dd` (which changes the lex filter and sema), on
`998418e`:

| Command | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo test -p borzoi-cst` | ok: 1347 unit, 4173 integration (71 ignored) |
| `cargo test -p borzoi-sema` | ok: 370 + 1924 (40 ignored) |
| `tools/cst-grid-base.sh 55629dd` | the directive grid's base is the same lines as at `a6b183f`; only the revision header differs, so I kept the committed base |

I did not rerun the sweeps, print or the featureless clippy/doc pair after the
rebase.

## What I did not check

- macOS. The manifest and base were generated on Linux.
- What happens past the grid's shapes, for example a directive inside a
  nested module. The debris rule's column is the `#`'s, which is right for
  a nested directive too, but no cell has one.
- A block comment that spans lines inside the arguments
  (`#foo A (*⏎*) .B`). The argument loop follows the filtered stream, and I
  have not seen how LexFilter treats it.

## For a reviewer

- The debris rule is the one place where this change still decides what
  follows the arguments. It applies only where the new reading differs from
  `main`'s. It never accepts more than `main` (the base check), and it never
  rejects a source FCS accepts that `main` accepted (the grid's FCS-accepted
  cells are exact, and its follower cells are held to `main`). When the
  declaration loop's rewrite lands, the rule can go, and the grid will say
  whether anything moved.
- `starts_line_left_of` counts columns in chars. A tab before the token
  counts as one.
- The base is from `a6b183f`. The other bases that `tools/cst-grid-base.sh`
  rewrote were restored. Only this grid's base is in the change.

# Round 1 (previous report)

Round 1 had a guard in the declaration loop (`after_directive`), which
round 2 removed. What follows describes round 1's commit, `b71af26`.

### What F#'s grammar says

`pars.fsy:483-517`:

```
hashDirective:     HASH IDENT hashDirectiveArgs
hashDirectiveArgs: /* empty */ | hashDirectiveArgs hashDirectiveArg
hashDirectiveArg:  string | INT32 | IDENT | pathOp | sourceIdentifier
string:            STRING
sourceIdentifier:  KEYWORD_STRING
pathOp:            ident | opName | ident DOT | ident DOT pathOp
                   | ident DOT ends_coming_soon_or_recover
```

- `STRING` is the regular, verbatim and triple-quoted string. A byte string
  is `BYTEARRAY`, so it is not an argument.
- `INT32` is the `INT32` token: an int with or without the suffix `l`, in
  any radix, plus the malformed numeric literal. Its value comes from
  `let n, _ = $1`, so this rule ignores the "bad max" mark the lexer puts on
  `2147483648`, and gives no range error. The rule `rawConstant` gives one.
- A lone identifier matches both `IDENT` and `pathOp: ident`. The
  reduce/reduce conflict goes to the earlier rule, so FCS gives `Ident`.
  FCS's tree confirms this.

**One thing the request had wrong.** You asked that any other token on the
line be "an error, as in FCS, and never read as a new declaration". That is
not FCS's rule. `moduleDefns: moduleDefnOrDirective moduleDefns` lets a
*module definition* follow a directive with no separator. FCS accepts each
of these:

- `#I "x" let x = 1`
- `#I "x" type T = int`
- `#I "x" open System`
- `#I "x" module M = begin end`
- `#I "x" exception E`

What it rejects is an *expression* there: an expression declaration needs a
separator (`moduleDefnsOrExpr`). That is why `#foo 1L "hi"` is an error. So
the change makes the declaration loop refuse an expression start straight
after a directive (and the rest of that row), and leaves definitions alone.

### The change

- `parse_hash_directive` (`decls_binding.rs`) is now that rule:
  - a string literal, except a byte string;
  - `2147483648` / `2147483648l` (`is_unsigned_int32_bad_max`) as an
    `INT32` constant with no error;
  - any other `INT32` by `token_is_int32_exponent`, the predicate the other
    `INT32` rules use;
  - a `KEYWORD_STRING`;
  - an identifier. One followed by `.` starts a `pathOp`;
  - an `opName` (`(+)`, `( * )`, `(*)`, `(|A|_|)`) starts a `pathOp`.

  A `pathOp` (`parse_hash_directive_path`) is a `LONG_IDENT`, built the way
  an expression's path is. An operator's tokens and an `ACTIVE_PAT_NAME` go
  inside it. A trailing `.` keeps the path and reports the missing
  identifier at the dot's end, as FCS does (FS0594, `LongIdent [A]`). The
  pattern parser's `opname_pat_kind_at` became `pub(super)` for this.
- The declaration loop (`decls.rs`) has an `after_directive` flag for the
  one token after a directive. An expression start there is "unexpected
  token". `needs_sep` is then set, so the rest of the row errors too.
  Definitions dispatch as before.
- The normaliser gains `NormalisedHashDirectiveArg::LongIdent` on both
  sides. FCS's is read with `fcs_syn_long_ident`, and ours with
  `long_ident_segment_texts`, the expression path's projection.

The coordinator's two cases:

- `#foo 1L "hi"`: now rejected, as FCS rejects it (#2152).
- `#foo 1l A.B`: accepted, with `[Int32 1; LongIdent [A; B]]`, which is
  FCS's tree.

### The grid

`parser_diff_hash_directive_args_grid::hash_directive_arguments_are_fcs_grammar`.

**Arguments:**

- one sample of every `TokenKind`. The `match` in `sample` names every
  kind, so a new kind fails to compile until it has a sample. Each sample
  is checked to lex to a token of its kind. The four trivia kinds are left
  out;
- 35 more spellings:
  - every form of `pathOp`: `A.B`, `A.B.C`, ``` ``a b``.C ```, `A .B`,
    `A. B`, `A.`, `A.1`, `A."s"`, `(+)`, `( * )`, `(|A|_|)`, `A.(+)`,
    `A.(*)`, `A.( * )`, `A.(|A|B|)`, `A.B.(+)`;
  - the other source identifiers;
  - `INT32`s: `1l`, `0x1l`, `0o7`, `0b1l`, `1_000`, `-1`, `-1l`;
  - the bad max and its look-alikes: `2147483648`, `2147483648l`,
    `2_147_483_648`, `02147483648`, `2147483649`;
  - look-alikes FCS rejects: `1u`, `1y`, `1UL`, `"s"B`, `@"s"B`.

**Positions:** each argument goes in five:

- `#foo N`
- `#foo N "hi"`
- `#foo "hi" N`
- `#foo N A.B`
- `#foo A.B N`

Each cell is followed by `let x = 0` on the next line.

**Definitions:** 13 module definitions (`let`, `let rec`, `type T = int`,
`type A.B`, `open`, two `module`s, `exception`, `[<A>] let`, `do ()`,
`#bar`, `#bar "s"`, `extern`), after `#foo` and after `#foo "hi"`.

989 distinct cells.

**Grading:**

- A cell FCS accepts must have our verdict, diagnostics (span and severity,
  warnings included) and tree. No exceptions.
- A cell FCS rejects we must reject. If our tree then loses the next
  line's declaration, the cell is pinned in `hash_directive_args_grid.txt`,
  and it must also be in `hash_directive_args_grid.base.txt`. That base
  comes from `main`'s parser at `64770f9`, via `tools/cst-grid-base.sh`,
  which now lists this grid.
- A cell where a *definition* follows the directive (the definitions above,
  and the samples `let`, `type`, `module`, `open`, `exception`, `do`,
  `extern`, `[<`, `#`, `namespace`) is held to `main`, not to FCS. If it
  diverges, it is pinned in the same manifest. See "Gaps" for why.

**What it found on the first run** (16 cells, before the last two fixes):

- byte strings taken as arguments (10 cells);
- `2147483648` refused (5 cells);
- `#foo type A.B`.

The first two are fixed. The third is a gap (below).

**The manifest** (75 lines):

- 61 cells where both sides reject and we lose the next line. FCS's tree
  loses it in 57 of them as well. In the other 4, FCS keeps it: an
  unclosed `[<` after the directive (`#foo [<`, `#foo "hi" [<`,
  `#foo [< A.B`, `#foo A.B [<`). `main` loses all four too (they are in
  the base). That is an existing recovery gap for `[<`.
- 14 definition cells that diverge (see "Gaps").

Against the base (90 lines): 70 of our 75 lines are in it.

- 20 of the base's lines we no longer lose. We keep the next declaration
  after `do`, `do!`, `match`, `match!`, `lazy`, `assert` and `do ()`.
- **5 lines are worse than `main`, and the grid accepts them by name, with
  the reason:** `#foo A.B` followed by `&&`, `&`, `+`, `..^` or `function`.
  - `main` read `#foo A.B` as `#foo A` plus debris from the `.`, and that
    happened to keep the next line.
  - Read as FCS reads it, the line ends in a stray infix operator or
    `function`. That carries the offside rule into the next line, and the
    `let` there is lost. `main` loses it the same way after `#foo &&`
    (in the base).
  - **FCS loses the `let` in all five** (checked with `fcs-dump`: FS0010,
    and the tree holds only the directive). Our directive's tree is now
    FCS's.

  The accepted list must still diverge, so it cannot go stale. I chose this
  over changing the general recovery after a trailing infix operator,
  which is not this change. If you want those kept anyway, that is a
  separate fix.

### Gaps, existing on `main` and not fixed here

1. **A type or module definition on the directive's line.**
   `#foo type T = int`, `#foo "hi" module M = N`, `#foo type A.B` and the
   like: FCS accepts, and we reject. Our LexFilter rewrites `type` and
   `module` when they are not at a line start, and the declaration loop has
   no arm for the rewritten token there. `main` gives the same (all 8 are in
   the base). It wants an issue.
2. **An inline definition followed by a declaration on the next line.**
   `#foo let y = 1` + `let x = 0`, the `let rec` and `[<A>] let` forms, and
   `#foo do ()` (only on `main`): FCS rejects, and we accept. FCS accepts
   `#I "x" let x = 1` alone. Its offside handling for an inline `let` after
   a directive evidently differs from ours when another declaration
   follows. I have not traced LexFilter for this. `main` gives the same. It
   wants an issue.
3. **The unclosed `[<`** losing a declaration FCS keeps (above).
4. **Not checked:** `rationalConstant`'s `INT32` arms (`pars.fsy:3553-3569`)
   also ignore the bad-max mark, but only `atomicUnsignedRationalConstant`
   (`:3574`) reports it. I did not check what our measure exponents do with
   `2147483648`. That is outside this change.

### Commands and results

All run through `nix develop --command`. The tests also ran under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

**Part 1.** These ran on the commit before its `boundaries.tsv` amend, which
changed only that table:

| Command | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` (featureless) | ok |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` (featureless) | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst` | ok |
| the same for `-p borzoi-oracle-harness` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-cst --no-deps --document-private-items` (featureless) | ok |
| `cargo test -p borzoi-cst`, first run | failed: the disk allowance ran out ("No space left on device"). I deleted `target/grid-base` and reran. |
| `cargo test -p borzoi-cst`, rerun | ok: 1343 unit, 4170 integration (70 ignored) |
| the grid groups (`--test all -- grid`), rerun | ok: 16 |
| `cargo test -p borzoi-oracle-harness` | **failed**: `hostile::coverage::the_checked_in_table_matches_the_workspace`. I had given the new grid a `pending 3` row in `boundaries.tsv`, which grew the pending backlog from 234 to 235. The row is now `not-applicable`, with the reason: every cell is a fixed text, so nothing is drawn from a hostile alphabet, and hostile source text belongs to the parser's corpus and recovery sweeps. Amended. |

**Part 2.** On `70fc113`, after the amend:

| Command | Result |
|---|---|
| `cargo test -p borzoi-oracle-harness` | ok: 257 unit (4 ignored), 7 + 15 + 5 + 1 in the other targets |
| `cargo test -p borzoi-sema` | ok: 370 unit, 1923 integration (40 ignored) |
| `cargo test -p borzoi-print` | ok: 55 + 5 (2 ignored) |
| `bash tools/ci/corpus-sweeps.sh cst sema` | ok: every step passed. The parser differential is 93/93 on the fixtures and 5964/6769 on the corpus, with the manifests unchanged. |

**Part 3.** `origin/main` moved from `87e54e3` to `a6b183f` (#2148, #2149:
`sema`, `lsp` and docs, with no file under `crates/cst`). I rebased onto it
with no conflicts, as ``b71af26``, and reran:

| Command | Result |
|---|---|
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo test -p borzoi-cst` | ok: 1343 unit, 4170 integration (70 ignored) |

I did not rerun `borzoi-sema` after the rebase. Its change on `main` (#2149)
added companion-corpus manifests and does not touch the parser.

### Mutations

Each was put in, run against the directive tests
(`--test all -- parser_diff_hash_directive`), and taken out with `git
checkout`. Every one fails the grid.

| Mutation | Result |
|---|---|
| no `after_directive` check in the expression arm | grid fails |
| byte strings accepted as arguments | grid fails (10 cells) |
| no bad-max arm | grid fails (15 cells) |
| an identifier followed by `.` read as a lone `IDENT` (no `pathOp`) | grid fails |
| no `opName` arm | grid fails (20 cells) |
| `INT32` back to `main`'s list (`Int`, `XInt`, `MalformedNumeric`) | grid fails (20 cells) |

### What I did not check

- `cargo test -p borzoi` (the LSP). The LSP reads a directive only by its
  name token (`xml_doc/source.rs`, `#light`/`#indent`), as does sema
  (`extension_names.rs`, `#r`/`#load`/`#I`). A directive can now hold a
  `LONG_IDENT` child. I read both consumers and neither walks into the
  arguments.
- Signature files. `parse_hash_directive` serves them too, but the grid
  draws only `.fs`. Expressions are not declarations there anyway.
- `tools/ci/project-corpus-gate.sh`.
- macOS. The manifest and base were generated on Linux.

### Notes for a reviewer

- The `after_directive` flag lives for exactly one token
  (`std::mem::take` at the loop head). In the expression arm,
  `needs_sep |= follows_directive` leaves the existing `depth > 0` path
  unchanged.
- `boundaries.tsv` has a `pending 3` row for the new grid, as its sibling
  cst grids do.
- The other `*.base.txt` files that `tools/cst-grid-base.sh` rewrote were
  restored. Only this grid's base is new.
