# Report: #2137, a member with no `=` takes the end of its type's body (split out of #1323), round 2

- Branch: `claude/member-without-equals-1323a`
- Commit: `04a5c2e`, one commit on `origin/main` at `a6b183f`. It replaces round 1's `7012b17` and keeps that commit's credit lines.
- Fixes #2137. This round answers review round 1 (`refs/reviews/claude/member-without-equals-1323a/1`).
- I did not run Codex or open a pull request.

## What was wrong

A regular member whose head stops before its `=` opens no right-hand-side block. Examples: `member this.M x` at the end of its line, `member this.`, a bare `member`, `default`, `override` and `static member`. But the object-model loop took the next `OBLOCKEND` as that block's close. That `OBLOCKEND` was in fact the close of the type's body. So the type ran on, and a declaration after it was lost from the tree or placed in the wrong module.

## What changes in round 2

Round 1's `stray_line_follows` exception is gone. In its place is the rule the coordinator gave:

- The member leaves the `OBLOCKEND` to the type **only** when the next source token after the closes begins a line no further in than the line of the enclosing `type` (or `and`), or when the file ends there.
- In every other case, recovery is exactly as on main. That covers a stray line further in, an `interface` block of the same type, and any object expression.

Where the change is:

- `crates/cst/src/parser/decls_member.rs`: the regular-member branch returns `!has_equals && self.type_ends_before_next_token()`. The new helper `type_ends_before_next_token` reads the next raw non-trivia token, so it sees the `type` keyword that the lex filter swallows.
- `crates/cst/src/parser/{mod.rs,cursor.rs,decls_type.rs}`: a new `Parser::type_line_indent` field. `parse_type_defn_at` sets it to the indentation of the `type` line, and of each `and` line, and restores the old value afterwards. A helper `line_indent_at` computes it.
- `crates/cst/src/parser/expr_atom.rs`: inside an object expression's braces, `parse_obj_or_computation_brace` clears the field and then restores it, because those members belong to no type definition.

I found no case where a plain `type` body and an augmentation or `interface` block needed different answers. The grid below covers each of them and finds nothing worse than main in any of them, so the fix is not limited to plain bodies.

## The grid (review finding P3)

`crates/cst/tests/all/parser_diff_member_without_equals_grid.rs` (`member_without_equals_recovers_as_fcs`) crosses:

- **10 heads:** `member this.`, `member this.M`, `member this.M x`, `member this.M (x)`, `member this.M [x]`, `member this.M : int`, `member`, `default`, `override` and `static member`.
- **5 containers:** `type T() =`, `type T =`, `type T with`, `type T() =` holding `interface I with` (member at column 8), and `module M⏎module A =⏎    type T() =` (a type in a nested module, member at column 8).
- **5 followers:**
  - `let after = 2`;
  - `do ()`;
  - a `;` line, then `let after = 2`;
  - `member this.N = 2`;
  - `interface J with`, followed by `member _.P = 2` four columns further in.
- **Placement:** each follower at every column from 0 to two past the member's, then `let z = 3` at column 0. Each head is also tried alone at the end of the file.

The shared helper, now named `check_recovery_grid_against_fcs` in `common/recovery.rs`, grades each source against FCS on three counts:

- **Lost declarations** (`loses`): an FCS declaration missing from our tree.
- **Placement** (`places`): a declaration in a different module scope from FCS.
- **Lost members** (`keeps N of FCS's M members`): counted recursively over types, interface blocks and nested modules.

The run is held first to a base file over main (`check_no_worse_than_base`: every line must already be in the base), then to an exact manifest. Every source FCS accepts must also match FCS's tree.

| | lost `let` | lost `do` | placement | lost members | total |
|---|---|---|---|---|---|
| main (`member_without_equals_recovery.base.txt`) | 789 | 49 | 90 | 58 | 986 |
| this change (`member_without_equals_recovery.txt`) | 544 | 0 | 0 | 58 | 602 |

**Nothing is worse than on main**, in any of the three counts:

- The 58 member-loss lines are the same on both sides. These are members after the broken head that main also drops. They are unchanged because the rule leaves those shapes alone.
- The 544 remaining `let` losses all have the follower indented, at column 1 or more. They are the stray-line shapes left as on main: 264 are `let after = 2` and 280 are `let z = 3`.

How the review's two sources are covered:

- **P2 source 1**, `type T with⏎    member this.M⏎  interface I with⏎    member _.P = 2`: the grid has this shape as the augmentation container with the `interface J with` follower at column 2. With the rule forced to always fire (mutation 2 below), it shows `keeps 1 of FCS's 2 members`. With the fix, it agrees with main.
- **P2 source 2**, `x` moving from `A` to `M`: the grid has this shape as the nested-module container with a follower at a column further in than the type line. Mutation 2 shows it, e.g. `places Let \`let z = 3\` in module[0], FCS in module[0]/nested@9`. The exact source, with its `interface I with` block inside the nested module's type, is **not** a grid cell. Its shape is graded, but the source itself is not.

The test is listed in `main.rs` and in `tools/cst-grid-base.sh`'s filter list. `crates/oracle-harness/src/hostile/boundaries.tsv` lists it as `not-applicable`, because it is a fixed table, not a generator over input values.

## Other manifests that moved, and why (relative to main)

- **`nested_module_scope.txt`:** 256 lines removed, 0 added, the same as in round 1. Losses go from 1190 to 1062, and 128 misplacements now agree with FCS. No line is new.
  - Round 1 needed its exception for 28 cells of the form `type T = member⏎            let q = 9`. The new rule leaves those cells as on main, because `let q` is further in than the type line.
- **`parser_corpus_diff.txt`:**
  - `Member/Member 12.fs` (`type U =⏎    member this.⏎⏎()`) and `Member 13.fs` (`static member P:` then `type B` at column 0) go from outside-damage to exact, 1/1/3 and 2/2/4. In both, the next token is at column 0, where the rule applies.
  - **Change from round 1:** `Expression/Object - Class 06`–`09.fs` (`{ new T() with⏎     member }`) are back to main's lines, outside-damage 1/1/3. Their members are in an object expression, not a type, so the rule does not apply. Round 1 had improved these four files; round 2 gives up that improvement, as "everything else stays as on main" requires.
- **`recovery_sweep.txt`:** `InRefParam_ExplicitInAttribute.fs@148` goes from outside-damage 4/4/7 to exact 5/5/7, as in round 1. Offset 148 is the `=` of `static member M(...) = ()`. With it deleted, the next line, at the type's column, is kept.
- **sema's `infer_corpus_dump.txt`** did not move.

All runs were on Linux. None of these moves is a platform difference.

## The 5 census bindings (finding P1 of #1323)

On `04a5c2e`, the whole-corpus inference dump (`BORZOI_INFER_DUMP_OUT`) is **byte-identical** to the one from round 1. Round 1's dump was itself byte-identical to main's at `64770f9`, including RelaxWhitespace2.fs's incompleteness census. So none of the 14 added census bindings (181 → 195), including the 5 not yet explained, comes from this change. They come with the glued-list change, which the #1323 report covers.

## Commands run, with results

Everything ran through `nix develop --command`. Tests ran under `setpriv --bounding-set=-dac_override,-dac_read_search`.

**Base file.** I ran `bash tools/cst-grid-base.sh` over `64770f9`, with its default target directory `target/grid-base`.

- **Other base files rewritten.** As in every run, the script also rewrote 7 other base files much smaller: `bracket_leftovers_grid`, `debris_grid`, `decl_sequence_grid`, `module_recover_grid`, `nested_module_scope`, `rhs_error_grid` and `unfinished_followers`. I reverted them. They may be stale on main.
- **Target-directory pitfall.** Sharing a `CARGO_TARGET_DIR` between the checkout and the base worktree makes cargo reuse main's parser for the checkout, so the grid silently tests the wrong parser. I hit this in round 1. In this round I used separate directories.
- **Base not regenerated after the rebase.** The base was not regenerated over `a6b183f`. That commit's cst changes add FCS's parser tables behind a test feature (#2129). They do not change the parser, and the grid's base check still passes after the rebase.

**On the pre-rebase head (`8d9690f` plus the fmt fix):**

- `cargo test -p borzoi-cst`: lib 1343 passed; `all` 4168 passed, 0 failed.
- `bash tools/ci/corpus-sweeps.sh cst`: every step passed except `parser-corpus-diff`, on the four `Object - Class` lines above. I regenerated with `BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-cst --test all parser_corpus_diff::parser_matches_fcs_over_corpus -- --ignored`, which passed. After that, the manifest's diff against main is only `Member 12` and `Member 13`.
- `bash tools/ci/corpus-sweeps.sh sema infer-corpus-dump`: passed.
- `cargo fmt --check`: failed on the formatting of `common/recovery.rs`. I ran `cargo fmt`, which changed whitespace only.
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`: clean.
- `cargo clippy -p borzoi-cst --lib -- -D warnings`: clean.
- `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst -p borzoi-oracle-harness`: clean.
- The featureless `cargo doc -p borzoi-cst --no-deps --document-private-items`: clean.

**After rebasing onto `a6b183f`** (#2129, #2141, #2148, #2149; the rebase had no conflicts):

- `cargo clippy --workspace --all-targets --all-features -- -D warnings`: clean.
- `cargo test -p borzoi-cst`: lib 1343 passed; `all` 4170 passed, 0 failed, 70 ignored.
- `cargo test -p borzoi-cst --test all -- --ignored parser_corpus_diff::parser_matches_fcs_over_corpus recovery_sweep`: 4 passed.
- The `infer_corpus_dump::` run with `BORZOI_INFER_DUMP_OUT`: passed, and the dump was identical (see above).
- `cargo test -p borzoi-oracle-harness --lib hostile`: 85 passed.

## Mutations

In each mutation I inserted a `return` as the first line of `type_ends_before_next_token`. I then ran the grid and `parser_diff_recovery::` and restored the file from a copy. `git diff` on `src` was empty afterwards.

- **Mutation 1: always `false`.** This is main's behaviour.
  - `member_without_equals_recovers_as_fcs` fails, with 384 lines added.
  - `recover_nested_module_scope_after_a_broken_declaration_matches_fcs` fails, with 256 lines added.
- **Mutation 2: always `true`.** This is round 0's broad fix, which ignores where the next token is.
  - The grid fails with 150 lines that are not in the base. These include review source 1's shape (`type T with⏎    member this.M⏎  interface J with⏎      member _.P = 2⏎let z = 3 | keeps 1 of FCS's 2 members`) and review source 2's shape (`module M⏎module A =⏎    type T() =⏎        default⏎       let after = 2⏎let z = 3 | places Let \`let z = 3\` in module[0], FCS in module[0]/nested@9`).
  - `nested_module_scope` fails too, with 148 lines removed and 172 added.

## Not checked

- The rest of sema's sweeps, sema's tests, `borzoi-print` and the lsp crate. The coordinator asked only for cst's tests and sweeps plus `infer-corpus-dump`.
- `tools/ci/project-corpus-gate.sh`.
- The exact text of review source 2 (see "How the review's two sources are covered").
- The full `corpus-sweeps.sh cst` after the rebase. I reran only the two sweeps whose manifests this change moves.
- Linux-vs-macOS manifest differences: I ran on Linux only, and none is suspected.

## Worth a reviewer's attention

1. **What the rule leaves broken.** It deliberately leaves the stray-line shapes broken, as on main: 544 lost `let`s in the grid, and the `nested_module_scope` cells with a line further in. The underlying fault is still there: the module loop's token-by-token drain does not pair a stray line's `BlockBegin`/`BlockEnd`. I have not filed an issue for it.
2. **Object expressions.** `{ new T() with member }` is back to main's behaviour, which gives up round 1's gains on four corpus files.
3. **Stale base files.** `tools/cst-grid-base.sh` regenerates 7 `*.base.txt` files much smaller on main.
4. **Shared target directory.** `tools/cst-grid-base.sh` must not share a cargo target directory with the checkout under test.
