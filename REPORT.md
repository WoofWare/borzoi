# Report: #1057, `(<@ @>)` and `(<@@ @@>)` are operator names

Branch `claude/quotation-operator-names-1057`, one commit on `origin/main`
(`5041286`): **`6393b68`** "cst: (<@ @>) and (<@@ @@>) are operator names (#1057)".

This session did only #1057, as the user's message asked ("Port one overnight
change for #1057"). The brief's other two tickets, #1054 and #1055, were not
started; their branches do not exist.

## The port

`git cherry-pick c5ba246fa` (from `origin/claude/night/train-cst`) onto
`origin/main` at `a143e35`, rebased at the end onto `fa9e47c` and then onto `5041286`, both without conflict.

**One conflict**, in `crates/cst/src/parser/decls_sig.rs`, the token-only
member-signature gate. #2080 (`( & )` names an operator only when the `&`
touches the `)`) had moved the `&` caveat out of the `( op )` arm's comment
and into the block comment above the `match`, which lists the forms that turn
on trivia the gate cannot see. I kept main's arrangement, added the commit's
two `LQuote`/`LQuoteRaw` arms, and added the quotation pair to that list ("a
`.. ..` or quotation pair with a comment or line break between").

**Removed from the commit:** the differential case `let r = { (<@ @>) = b }`
in `diff_ast_paren_op_value_quotation`. The overnight commit says it relied on
#1055 (operator-named record fields) sitting below it on the night branch.
#1055 is not on `main`, and the case fails there with an AST divergence. #1055's
port can add it back.

**Does the argument still hold on today's `main`?** The change makes the
quotation pair a second kind of two-token operator name, read by the same
`two_token_op_name_at` → `paren_op_value_len_at` / `consume_paren_op_value`
path the range step `.. ..` already takes on `main`. I read today's
`paren_op_value_len_at`. #2080's `&` adjacency rule sits in its single-token
branch, after the two-token check, so it neither blocks nor is bypassed by the
pair. Every caller (`pat.rs`, `decls_sig.rs`, the expression atom) still goes
through those two functions. Nothing the change relied on has been lifted. The
whole cst, sema and assembly suites pass on the port.

## The findings

### [P2] The damage sweep's oracle decodes `(<@@>)` and mismatched pairs wrongly: real, fixed

**Reproduced.** I added two seeds:
`quotation_lookalike_operator_members.fs` (extension members `(<@@>)` and
`( <@@@@> )`, single-token operators) and
`damaged_mismatched_quotation_operator_members.fs` (`(<@ @@>)` and
`( <@@  @> )`). Against the overnight `member_name`, the ordinary
`infer_extension_damage_sweep::sampled_perturbations` failed on the look-alike
seed: "FCS declares extension `op_Quotation` … which the file's names miss"
(and `op_QuotationUntyped`), clean and perturbed. The decoder named
`(<@@>)` `op_Quotation`, where FCS names it `op_LessAtAtGreater`. The
mismatched seed did **not** fail. The product over-declares (a `<@` or `<@@`
in a damaged region may declare either quotation name), so the wrong name
the decoder gave a mismatched pair was concealed rather than caught. That is
the concealment the finding describes.

**Fix.** `member_name` keeps tokens apart (`split_whitespace`): `["<@", "@>"
| "@@>"]` is `op_Quotation`, `["<@@", "@@>" | "@>"]` is
`op_QuotationUntyped` (FCS names a mismatched pair after its opener), `["..",
".."]` is `op_RangeStep`, one token is compiled as itself, and any other
multi-token operator text is `None`.

**The class, by a property.** I did not use the census's logical name: its
`SymbolName` is FCS's `DisplayName`, and adding a field to `fcs-dump` was more
change than needed. Instead the sweep now checks, for every extension use
whose range text spells an operator, that `member_name(range text)` equals
`member_name(FCS's DisplayName)`. The display name spells the operator
canonically (`( <@ @> )`, `(<@@>)`). That holds the decoder to FCS on every
seed and every perturbation, not just the cases found by hand. With the
overnight decoder put back, it fails on **both** new seeds, the mismatched one
included ("the use `<@ @@>` … reads as `op_LessAtAtAtGreater`, but FCS names
its symbol …"). With the fix it passes.

The property needed two narrowings, both visible in the runs:
- It is limited to operator spellings (`is_operator_spelling`). On the first
  run, active patterns differed only by FCS's display parentheses
  (`|Big|_|` vs `(|Big|_|)`), and one perturbation had an FCS range over the
  keyword `with`. Neither is this finding's class.
- The full sweep (`full_sweep`, ignored) then failed 92 times, all in
  `active_pattern_member` and its damaged twin, after an inserted `|`, `.`,
  `->`, `=`, `<`, `>` or `@` broke the active-pattern name (`member
  s.(= |Big|_|)`). FCS names that symbol `****`, displayed `( **** )`, over a
  range holding a fragment such as `|` or `|=`. No name is spelt there, so the
  check skips a symbol named `****` whose range text holds no `****`. I took
  `****` to be FCS's placeholder for an operator name it could not read from
  what the sweep shows. I did not confirm it in FCS's source: `../fsharp` is
  not checked out in this container. **A reviewer may want to check that
  exemption.** With it, the full sweep passes.

The product's own decoder (`parenthesised_operator` in
`sema/src/resolve/extension_names.rs`) has the same joined-text mapping
(`"<@@>" => op_Quotation`). It also adds each token's own compiled name, so
`(<@@>)` still declares `op_LessAtAtGreater`, and the look-alike seed passes
under the full sweep. I left it as it was.

### [P3] FCS accepts a line break inside the quotation name: real, now recorded as a divergence

**Reproduced** with `fcs-dump ast` (built from `tools/fcs-dump`):
- `let x =⏎    (<@⏎      @>)` → `ParseHadErrors: false`, `op_Quotation`
- `let (<@⏎      @>) a = a` → accepted, `op_Quotation`
- `let x = (<@@⏎ @@>)` → accepted, `op_QuotationUntyped`
- `let x = (<@ (* c *)⏎ @>)` → accepted, `op_Quotation`
- `let x =⏎    ( ..⏎      .. )` → **rejected** ("Unmatched '('"), so the
  claim was true of the range step only.

I kept the spaces-only restriction, which the brief allows. Accepting line
breaks would put a newline inside an `IDENT_TOK` that `op_name` must read,
across the lex filter's offside handling. That is more than this port should
take on. Corrected:
- `two_token_op_name_at`'s doc: FCS takes a comment between the two tokens,
  a line break between the quotation markers but not between the `..`s, and
  a mismatched pair with an error.
- `paren_operator_value_quotation_near_misses_are_errors` (unit test): its
  doc now says these are *our* errors, and points to the pin.
- `quotation_name_near_misses_are_our_errors` now asserts that FCS accepts
  the two line-break spellings as well as the comment one, and that we reject
  all three and the two mismatched pairs.
- `docs/fcs-divergences.md`: the entry is now "A comment or line break inside
  a two-token operator name is an error", with the line-break example and the
  `.. ..` exception.

## The recovery check

New grid `crates/cst/tests/all/parser_diff_quotation_op_name_grid.rs`:
- **9 spellings**: `(<@ @>)`, `(<@@ @@>)`, `( <@   @> )`, the two mismatched
  pairs, comment-split, line-split, and the single-token `(<@@>)` and
  `(<@@@@>)`.
- **5 places**: `let x = OP`, `let OP a = a`, `let y = M.OP 1`, a static member
  `static member OP (a: T) = a`, and an SRTP trait call.
- **Each declaration whole and cut short**: after the `(`, after each marker,
  after the `)`.
- **5 surroundings**: nothing or `let a = 1` before; `let b = 2`, a stray `;`
  line then `let b = 2`, or `do ()` after; and a stray `;` line before.
- All under `module M`.

Every cell FCS accepts must parse to FCS's verdict and tree. The only
exceptions are cells holding the recorded comment or line-break spellings,
and any other mismatch fails hard (none does). Every unit FCS keeps (the first
declaration included, the module header left out) that we lack under its key
is pinned in `tests/manifests/quotation_op_name_grid.txt`. Each must also be
lost by `main`'s parser, per `quotation_op_name_grid.base.txt`, which
`tools/cst-grid-base.sh` generated over `main` at `a143e35`. The grid is now in
that script's list. The parser didn't change between `a143e35` and `fa9e47c`,
so I did not regenerate the base after rebasing.

The run cost: the script regenerates every grid's base file, and the other
seven came back much smaller because `main` has improved since they were
generated. I reverted all seven and committed only the new grid's base.

**Result:** 36 cells differ from FCS, all the recorded comment or line-break
divergences on sources FCS accepts. The 40 lost declarations are **exactly
the 40 `main` loses** (the sets are identical), so this change loses nothing
`main` keeps, and also recovers nothing `main` doesn't. **None of the 40 is
#2091, #2094, #2095 or #2096.** They fall into two groups:
- **37: a `static member OP` with no arguments or body, cut short.** It loses
  the declaration after it (`let b`, or the `do ()`). This happens for every
  spelling, including the single-token `(<@@>)` and `(<@@@@>)`, which this
  change does not touch. So it looks like a general gap in recovering a
  member head cut short in a type body, not something specific to quotation
  names. I did not test `static member (+)` on its own to confirm, and I did
  not file an issue (the rules forbid it). The coordinator may want one.
- **3: `let y = M.(<@⏎ @>) 1`**, where FCS keeps an `Expr` at the `let` and
  we don't (a neighbour of the recorded line-break divergence).

A row for the grid is in `crates/oracle-harness/src/hostile/boundaries.tsv`
(`not-applicable`, closed token tables).

## Mutations

- Took the two quotation pairs out of `two_token_op_name_at`. These failed:
  `diff_ast_paren_op_value_quotation`, `diff_sig_paren_op_value_quotation`,
  the new grid, `paren_operator_value_quotation` and
  `paren_operator_value_quotation_near_misses_are_errors`. Restored.
- Took the `LQuote`/`LQuoteRaw` arms out of the signature gate
  (`decls_sig.rs`). These failed: `diff_ast_paren_op_value_quotation` (the
  trait-call and constraint cases) and the new grid (it loses declarations
  `main` keeps). Restored.
- Put the overnight whitespace-stripping `member_name` back. The sweep failed
  on both new seeds (above). Restored.
- I did not re-run the overnight commit's own mutations of `op_name`'s table
  entry or of sema's joined spellings. Their tests are unchanged and pass.

## Commands and results

All under `nix develop --command`; tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`. Machine: 4 cores, Linux.

| command | result |
|---|---|
| `cargo test -p borzoi-cst -p borzoi-sema -p borzoi-assembly --no-run` | built |
| `dotnet build tools/fcs-dump -c Release`, then `fcs-dump ast` probes | as above |
| `cargo test -p borzoi-sema --test all infer_extension_damage_sweep::` (old decoder, new seeds) | FAILED, look-alike seed (the reproduction) |
| same, with the fix and the name property | first run: failed on active-pattern display parens and a `with` range (narrowed); then ok |
| `cargo test -p borzoi-cst --test all parser_diff_operators::` | first: failed on `{ (<@ @>) = b }` (needs #1055, removed); then ok |
| `cargo test -p borzoi-cst --test all -- parser_diff_operators:: parser_diff_quotation_op_name_grid::` | ok after generating the manifest |
| `bash tools/cst-grid-base.sh` | first run wrote no base for the new grid (its hard assertion fired first over `main`; reordered); second run ok |
| `cargo fmt --check` | one formatting fix applied, then clean |
| `cargo test -p borzoi-cst` (before rebase) | lib 1345 passed; all 4146 passed, 69 ignored |
| `cargo test -p borzoi-sema -p borzoi-assembly -p borzoi-print` (before rebase) | assembly 592 + 493, print 55 + 5, sema lib 371 passed; stopped at the 30-minute background limit inside sema's integration binary |
| `cargo test -p borzoi-sema --test all` (before rebase) | 1923 passed, 40 ignored |
| `bash tools/ci/corpus-sweeps.sh cst sema` (before rebase) | every step ok but `infer-extension-damage`, whose `full_sweep` failed 92 times on the `****` placeholder (above) |
| `cargo test -p borzoi-sema --test all infer_extension_damage_sweep:: -- --include-ignored` (after the exemption) | 3 passed, `full_sweep` included |
| `cargo test -p borzoi-oracle-harness --lib hostile` | 85 passed (before and after rebase) |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean (before and after rebase) |
| `cargo clippy -p borzoi-cst / borzoi-sema / borzoi-assembly --lib -- -D warnings` | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps [--all-features] --document-private-items -p` cst, sema, assembly | clean, with and without features |
| after rebasing onto `fa9e47c`: `cargo test -p borzoi-cst -p borzoi-assembly -p borzoi-sema -p borzoi-print` | cst lib 1345, all 4171 passed (70 ignored); assembly 592 + 493; print 55 + 5; sema lib 371. The container restarted during sema's integration binary, so I re-ran `cargo test -p borzoi-sema --test all`: 1923 passed, 40 ignored |

After the second rebase onto `5041286` (#2123, which reads source checksums from PDBs in `borzoi-assembly`; nothing near operator names), I re-ran: `cargo fmt --check` (clean); workspace clippy (clean); `cargo test -p borzoi-oracle-harness --lib hostile` (85 passed); `cargo test -p borzoi-assembly` (593 + 494 passed, 6 ignored). I did not re-run the cst and sema suites after this second rebase: #2123 touches only PDB reading, which neither suite's parser or name code reads.

## Not checked

- The whole-project gate (`tools/ci/project-corpus-gate.sh`) and `cargo test
  -p borzoi`: the brief asks for those only on the last branch of the three.
- The corpus sweeps were not re-run after the rebase. `main`'s changes since
  were print-wire tests, an oracle-harness test helper and CI scripts; no
  parser or sema code.
- The `****` placeholder's origin in FCS's grammar (no FCS source here).
- Whether the 37 member-head losses also happen for ordinary operators
  (`static member (+)`).
- No codex review, as the rules say.

## For the reviewer

- The commit's trailer is `Co-Authored-By: Claude Opus 5.5`, not the brief's
  `Claude Opus 5.6`: this session ran on Opus 5.5, and I didn't want the
  trailer to name the wrong model. Change it if the coordinator wants
  uniformity.
- The name property's two exemptions in `infer_extension_damage_sweep.rs`
  (operator spellings only, and the `****` placeholder).
- The grid's "clean input is exact" exemption is by text match on the two
  recorded spellings (`is_recorded_divergence`).

## Round 2: the review of `1839e6f` (the coordinator's copy of `6393b68`)

The branch is now `1839e6f` plus **`0c509c7`**, which fixes the review's
findings 3 and 4. I force-pushed the branch from `6393b68` to `0c509c7` with a
lease. I left findings 1 and 2 alone in the parser, as the coordinator asked,
because `main` already does the same thing with `(+)`.

### Findings 1 and 2: the same as `(+)` on `main`

Our parser, CST nodes for `b`:

| source | `main` | this branch |
|---|---|---|
| `module M⏎type T() = static member (<@ @>) (a: T)⏎let b = 2` | `LET_DECL` in the module (the name is an error there) | `MEMBER_LET_BINDINGS` inside `T` |
| `module M⏎type T() = static member (+) (a: T)⏎let b = 2` | `MEMBER_LET_BINDINGS` inside `T` | the same |
| `module M⏎let inline f< ^t when ^t : (static member (<@@ @@>) =⏎let b = 2` | its own `LET_DECL` | nested `LET_OR_USE_EXPR` |
| `module M⏎let inline f< ^t when ^t : (static member (+) =⏎let b = 2` | nested `LET_OR_USE_EXPR` | the same |

Reading the quotation pair as a name makes these sources reach the gap that
ordinary operator names already have on `main`. Per the coordinator, they wait
for the parser tables (with #6 and #1394). The `main` rows come from
`origin/main` at `5041286`, and the branch rows from `6393b68` (the same tree
as `1839e6f`), each printed by a throwaway example binary in its own worktree
and build directory.

### Finding 3: the name check compared the decoder with itself; fixed

- `CensusUse::logical_name()` exposes the census's
  `Identity.LogicalName` (FCS's `m.LogicalName`).
- The sweep now compares the decoded name with it. A missing logical name
  counts as a violation.
- The full sweep then failed 400+ times where FCS recovers a broken operator
  member as a property, whose logical name is `get_op_…` or `set_op_…`. So
  the check also accepts the decoded name with an accessor prefix
  (`ACCESSOR_PREFIXES`); the comparison is still exact.
- The `****` exemption stays.
- **Mutation:** with the old whitespace-joining decoder put back, the
  sampled sweep now fails on the look-alike seed through the name check
  itself ("the use `<@@>` … reads as `op_Quotation`"), as well as on the
  mismatched seed. Restored.
- **Full sweep:** 3 passed.

### Finding 4: cuts at spaces missed `(<@@ @@>`; fixed

- `declarations` cuts after every token `borzoi_cst::lexer::lex` reads in the
  spelling.
- The test asserts that every spelling is cut before its `)` in every
  place. That assertion fails on the old generator ("no cell cuts
  `(<@ @>)` before its `)`") and passes on the new one.
- I regenerated the base over `main`. Only its revision line moved.
- The grid's manifest didn't move either: the new cells lose nothing, on the
  branch or on `main`.

### Commands (round 2)

| command | result |
|---|---|
| example binary over `main` and `6393b68`, the four sources above | the table |
| `tools/cst-grid-base.sh` (from the 1057 worktree, `CARGO_TARGET_DIR=target/grid-base`) | the new grid's base: only its revision line moved; the other seven base files reverted |
| `BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-cst --test all -- parser_diff_quotation_op_name_grid::` | ok, manifest unchanged |
| the same with the old generator and the new assertion | FAILED (the mutation) |
| `cargo test -p borzoi-sema --test all infer_extension_damage_sweep::` | ok; with the old decoder: FAILED (the mutation) |
| `… infer_extension_damage_sweep:: -- --include-ignored` | first run FAILED on `get_`/`set_` accessors; after the fix, 3 passed |
| `cargo fmt --check`; workspace clippy; `cargo clippy -p borzoi-sema --lib`; `cargo doc` (-D warnings) on sema and cst | clean |

Not re-run for round 2: the whole cst and sema suites and the corpus sweeps.
The round changes only the two test groups above and adds one accessor to
sema's test `common`.
