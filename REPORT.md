# #1640: `( & )` names an operator only when the `&` touches the `)`

- Commit: `ca8f11517f4e1ae7a708a6d029bbfb37c89334ba` on `claude/ampersand-operator-name-1640`, one commit on `e75dc8ba`.
- `main` has since gained `cbba6969` (#2068, sema only). I did not rebase onto it, so that the pushed commit is the one tested.
- Result: every check below passed. Nothing is known to be broken.

## Which night commit, and why

I ported `dc0abd21e`. The two commits have the same product code, tests and manifest change. The only difference is a comment on the signature-member gate in `decls_sig.rs`:

- `dc0abd21e` puts one note at the top of the `match`. It names both forms the gate admits and `parse_member_sig` then rejects: `( & )`, and a `.. ..` pair with a comment between.
- `3e931bb25` leaves the `.. ..` note where it was and adds a second note about `&` on the operator arm.

One note covering both exceptions is easier to keep true, and that commit is the later one.

## Conflicts

None. The cherry-pick merged without conflict, and so did two later rebases onto newer `main`.

## What I changed from the night commit

- **Two source citations.** `main` has moved its `dotnet/fsharp` pin to SDK 11.0.100's compiler (#798), so the lines moved: `LexFilter.fs:2712` is now `2707`, and `pars.fsy:7049` is now `7051`.
- **Eight more sources in `diff_amp_operator_name_spacing`.** The night tests had no line break, no `match` pattern and no member constraint, though the claim covers them. Added: a line break after the `&`, a line comment after it, a line break before it, a `match` pattern (both spacings), a static-member constraint (both spacings), and a signature `val` with a line break after the `&`.
- **A fresh commit message.**

## Does the argument still hold on today's `main`?

Yes. I checked:

- **FCS's source at the current pin.** `operatorName` still has no `AMP`. LexFilter still turns `&` into `ADJACENT_PREFIX_OP` only when the next token is adjacent.
- **The gate.** Every parenthesised-operator position still goes through `paren_op_value_len_at`. The one lookahead that does not is the signature-member gate described above.
- **`borzoi-print`, which writes operator names as `( op )`.** Its `Operator` type refuses `&` (`RESERVED_SYMBOLS` in `names.rs`), so it cannot print the form this change rejects.
- **#1639, the commit below this one on the night branch.** It is not on `main`, and this change does not need it.

## Manifest

Regenerated on `e75dc8ba`; the result is identical to what is committed. One line moves:

- `"( & ) p"`: `fcs-rejects(FS0010) we-accept-another-tree` becomes `both-reject(FS0010)`. We used to accept it, as FCS does not; now both reject. This is the ticket's "done when".

No other manifest moved in the cst suite or the cst sweeps.

## Checked against FCS itself

A throwaway test, not committed, compared our verdict with FCS's, and the tree wherever both accept, over 86 positions:

- implementation files: expressions, dotted segments, binding heads, patterns, member definitions, member constraints;
- signature files: `val`, `abstract`, `member`, `static member`, `override`, `default` and constraints.

**`&`: 10,406 sources, no disagreement.** Each position had every pair of 11 gaps, one before the `&` and one after. The gaps were: nothing, one space, three spaces, LF, CRLF, an indented line break, a block comment with and without spaces, a two-line comment, a line comment, and an `#if`/`#endif` pair.

- FCS accepts 745 of them, all with nothing between the `&` and the `)`, and our tree is the same in all 745.
- `member val (&) = 1` is the one position where FCS accepts no spacing.
- Without this change, 5,845 of the 10,406 are wrongly accepted.

**The other operators: 19,092 sources, unchanged.** 37 operators, including `&&`, `&&&`, `&+`, `~&`, `~&&`, `*`, `..`, `?` and `<@`, with six gap pairs each. Our verdicts, and whether our tree matches FCS's, are the same with and without the change. We agree with FCS on all but two operators, both different before this change too:

- `(or)`: we accept, FCS rejects (504 sources). Deliberate, in `docs/fcs-divergences.md`.
- `(mod)`: we reject, FCS accepts (504 sources). Already #1859.

## Mutation

I removed the three-line `Token::Amp` guard from `paren_op_value_len_at`. All three tests failed:

- `parser::tests::expressions::spaced_amp_names_no_operator`
- `parser_diff_prefix_operator_grid::diff_amp_operator_name_spacing`
- `parser_diff_prefix_operator_grid::diff_prefix_operator_grid` (the manifest line moved back)

This ran before I added the eight sources. The differential stops at its first failing source, so the mutation does not show each new one failing by itself; the probe's 5,845 wrongly accepted sources cover those positions and gaps.

## Commands and results

All through `nix develop --command`; the cst tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

On `552037a8`, the same change on `2d89a663`:

| Command | Result |
|---|---|
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | passed |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | passed |
| `cargo doc --no-deps --all-features --document-private-items -p borzoi-cst`, `-D warnings` | passed |
| the same `cargo doc` without `--all-features` | passed |
| `cargo test -p borzoi-cst --no-fail-fast` | lib 1341 passed; `all` 4101 passed, 69 ignored; doc tests 1 ignored |
| `bash tools/ci/corpus-sweeps.sh cst` | all 13 steps passed |

On `ca8f1151`, the pushed commit, after rebasing over #2065, #2066 and #2067:

| Command | Result |
|---|---|
| `cargo fmt --check` | passed |
| `BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-cst --test all parser_diff_prefix_operator_grid::` | no file changed |
| `cargo test -p borzoi-cst --test all parser_diff_prefix_operator_grid::` | 2 passed |
| `cargo test -p borzoi-cst --lib` | 1341 passed |
| `cargo test -p borzoi-cst --test all print_roundtrip::` | 385 passed, 45 ignored |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | passed |
| `bash tools/ci/corpus-sweeps.sh lsp-parser-corpus resolve-corpus` | both passed |

The only failures were the three the mutation was meant to cause.

## Not checked

- The whole cst suite and the cst sweeps on the final commit: they ran before the last rebase.
- `cargo test` for `borzoi-sema`, `borzoi` and the rest of the workspace, and the other sema and lsp sweeps.
- `tools/ci/project-corpus-gate.sh`.
- The recovered tree for a rejected `( & )`: neither the tests nor the probe compares it with FCS's.
- The probe at language versions other than the default. The grid covers its own cells, `( & ) p` among them, at every version.

## For the reviewer

- The guard reads the source byte after the `&` and requires a `)`. That is the same as FCS's adjacency test here, because the token that follows must be `)` anyway.
