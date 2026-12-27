# Report: claude/unclosed-bracket-in-a-head

Branch head: **b6fc45e** (one commit on origin/main 7ba24c3, author Claude).
A first push, e2c810e, went up before its checks had finished; its `cargo fmt --check`
then failed on one long line in `decls_type.rs`. b6fc45e is e2c810e after `cargo fmt`
with no other change, force-pushed.

The coordinator has since said that, under the new recovery rule, 1059 need not wait for
this fix and to keep the branch only because it was already written. It is independent
of 1059 and 1323: it applies to 7ba24c3 on its own.

## The change

`type A = b[` with no `]` leaves the lex filter's bracket context open to the end of the
file, so no block end closes the type. On main the type definition then takes a column-0
`let z = 1` as a member binding of the type, and the module loses `z`.

FCS ends the definition before a `let`, `open`, `exception` or attribute (`[<`) that is
the first token on a later line, and keeps that declaration as the module's. It keeps
nothing more before `type`, `module`, `and`, `do`, `member` or a bare name. The parser
now does the same:
- `types.rs` flags the unterminated array suffix;
- the abbreviation arm in `decls_type.rs` admits no members when that flag is set and the
  next token starts a later line with one of those four;
- the module loop in `decls.rs` then takes the declaration without a separator.

I used FCS's keyword set rather than the column rule from the coordinator's message. FCS
keeps an indented `let` but never a `type`, `do` or `module`, so a column rule disagrees
with it both ways.

## Tests

`parser_diff_recovery::recover_unclosed_array_type_ends_before_the_next_declaration` covers
17 sources:
- 13 that FCS recovers;
- 4 negatives: `type C`, `module N`, `and C` and a bare `z` on the next line.

For each source it asserts that our declaration keys equal FCS's exactly, and it also runs
`assert_recovered_trees_agree`. The exact-key check matters: `assert_recovered_trees_agree`
alone passes on main, because the grader counts the lost `z` as damaged.

## Twins (fresh targets, sources touched; F# / main / branch)

28 sources:
- **FIXED, 13**: the branch now matches F# where main lost the declaration. They are
  `b[`, `b[,`, `int[`, `b[] [`, `open` then `let`, `[<A>]` before `let`, `exception`,
  a comment line, a blank line, an indented `b[`, an indented `let`, `let x = 1` before,
  and `[<X>]` before, all followed by `let z = 1` or `let w`.
- **Unchanged and equal to F#, 11**: `do ()`, `type C`, `module N`, `member`, `and C`,
  bare `z`, `b<int[>`, `(b[)`, the record field `{ X: int[ }`, and others.
- **Changed but not a loss, 3**:
  - `type A = b[\n  let z = 1\nlet w = 2`: F# has `Let@14 Let@24`. Main has neither. The
    branch has `Expr@14`, which is closer to F# but still not equal.
  - The same inside `module M =`: also `Expr`.
  - `type A = b[\nlet z = 1\ntype B = int`: the branch keeps `z` as F# does, and also
    keeps a `Types@22` that F# drops. Main kept neither.
- **Same as main and not equal to F#, 1**: `module M =\n  type A = b[\nlet z = 1`. F# keeps
  `z` inside the nested module; main and the branch keep only the type.
- **Worse than main: none.**

## Random search (seed 2211, pool "ub": corpus files ≤ 8 KB plus grid templates, 1–3 token edits each)

| | count |
|---|---|
| Cases | 4056 |
| Cases F# accepts | 1104 |
| Verdict = F# on main / branch | 4036 / 4036 |
| Branch identical to main (verdict, tree, declarations) | 4032 |
| **Worse** (any class) | **0** |
| Better: a declaration F# keeps that only the branch keeps | 13 |

Smallest better case: `type A  = int[\nlet z = 1\n`.
No case changed a verdict, and no tree in code F# accepts changed.

## Mutations (log mut-ub.log; restored with `git checkout`, then sources touched)

| Mutant | Result |
|---|---|
| never set the flag | new test fails |
| keep the separator requirement | new test fails |
| admit members anyway | new test fails |
| any next token ends the type | new test fails (on the `type C` negative) |

## Checks (CARGO_TARGET_DIR separate; via `nix develop --command`, tests under `setpriv`)

| Command | Result |
|---|---|
| `cargo fmt --check` | failed on e2c810e (one line); passes on b6fc45e |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | ok |
| `cargo doc` for borzoi-cst, `--all-features` and featureless (`-D warnings`, private items) | ok |
| `cargo test -p borzoi-cst` | lib 1354 passed; `all` 4201 passed, 73 ignored |
| borzoi-print tests | 55 passed; 5 passed, 2 ignored |
| `cargo test -p borzoi-sema` | lib 370 passed; `all` 1925 passed, 40 ignored |
| `bash tools/ci/corpus-sweeps.sh cst sema` | ok (parser corpus 6769 files, 5964 match, as on main) |

The tests ran on e2c810e. b6fc45e differs from it only in formatting, so I did not rerun
them. The sweeps ran on b6fc45e.

## Not checked

- `cargo test -p borzoi` (lsp).
- The project-corpus gate.
- No codex review (that is the coordinator's job).

## Notes for the reviewer

- The flag is set by `parse_type` and read by the one abbreviation site. The arm clears it
  before `parse_type`, so a stale flag from an earlier type cannot leak in.
- `type_ended_at_unclosed_suffix` lives on `Parser` because the module loop's separator
  check runs after `parse_type_defn` has returned.
