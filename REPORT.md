# Report: port of #1323 (glued list pattern)

- Branch: `claude/glued-list-pattern-1323`
- Commit: `a4db3e5`, a single commit on `origin/main` at `5041286`
- Ported from: `bd882d291` on `origin/claude/night/fix-cst-offside-patterns`
- I did not run Codex or open a pull request.

## What the change does

When a list pattern sits right against a binding or member name (`member this.Item[i] = …`, `let f[x] = …`, `get[i]`, or a `match` arm `Some[x]`), the lex filter puts a `HighPrecedenceBrackApp` marker before the `[`. On main, the pattern parser saw only the `HighPrecedenceParenApp` marker (the one before a `(`) as the start of an argument. So the head was read as a plain value and the rest of the line was recovered as errors. FCS reads a glued list the same way it reads a spaced one.

The port adds `is_adjacent_app_marker` to `crates/cst/src/parser/pat.rs`. That function accepts both markers, and it is used in two places: where `is_function_form` promotes the head, and where `sweep_curried_arg_pats` skips the marker. A glued list counts as one argument group.

## Does the commit's argument still hold on today's main?

The core claim does. On `a143e35` (the base when I started) and on `a349e07`, a glued list after a head is still not taken as an argument. I checked this with the new grid, `parser_diff_glued_brack_pat_grid::glued_brack_pattern_grid`: it fails with the `pat.rs` change undone (mutation A below).

Two other parts of the overnight commit are superseded by main:

- **The overnight `decls_member.rs` change**, which declined `with` after a property name that has an argument (`not_property_name`). Main, through #1932, already has `MemberHead::{Name, Applied, Pattern}` and reports FS0554 ("a property with accessors takes no type parameters or arguments before its `with`"), while still building `GET_SET_MEMBER`. I resolved the conflict by keeping main's version of that file. With glued lists swept as arguments, main's `MemberHead::Applied` path already covers the night's extra case, `member this.Item[i] with get() = 1`.
  - The overnight test `property_name_with_argument_before_accessor_is_rejected` asserted that no `GET_SET_MEMBER` is built, which contradicts main's FS0554 tree. I replaced it with `property_name_with_glued_list_before_accessor_is_refused`. That test checks that the glued forms `member this.Item[i] with get() = 1` and `static member P[i] with set v = ()` are lossless, give the same errors and shape as the spaced forms, and give errors containing "takes no type parameters or arguments".
  - The two accessor heads `member this.P[b] with get() = 1` and `static member P[b] with set v = ()` are also held to FCS's verdict in the grid (`VERDICT_ONLY_HEADS`).
- **The overnight `swept_any: bool` return of `sweep_curried_arg_pats`**. Main already returns a `usize` count of argument groups (#1921, #1932). I kept the count.

## Findings

### [P1] sema inference manifest for RelaxWhitespace2.fs

This reproduces on the port. `crates/sema/tests/manifests/infer_corpus_dump.txt` moves for `RelaxWhitespace2.fs` to `alone 3bb112744ce218bd/49 dir 5fcf1e775039d496/49`, the exact value the finding predicts.

**Why it moves:** sema's `SyntaxRecovery::clean_through` (`crates/sema/src/recovery.rs`) declines inference for any binding that comes after a recovery span starting before the node's end. In effect, nothing is inferred after a file's first parse recovery.

- On main, the first recovery in RelaxWhitespace2.fs is at line 1499 (`static member F[…`, glued, offset 24311). It is followed by a run of "unexpected token" errors to line 1534, and the members F, G, A'…G' are discarded.
- On the port, the first recovery is at line 3562 (offset 60003, `unsupported token RParen`). That error, and the member-constraint error at line 3568, are present on both main and the port.

So the window in which inference commits grows. I diffed the full dump from main against the port's (`BORZOI_INFER_DUMP_OUT`), and only RelaxWhitespace2's `alone`/`dir` sections differ. There are 7 new committed facts:

- binder types for `f'` (offset 56275, near line 3424), `f` (58972), `g` (58986), `bbbb…` (59025) and `cc` (59172);
- two expression types, both `Int32`, at 59165 and 59177 (the uses in `aaaaa (bbbb, cc)`).

Each one sits in the region between the two first-recovery points, so I regenerated the line. The census of incomplete bindings grows from 181 to 195. That is expected: more of the file now parses into bindings that inference then sees. The restored members F, G and A'…G' account for 9 of the 14. **I did not pin down the other 5.** They don't change any line of the exact manifest, but a reviewer may want to look at them.

### [P2] Accessor argument limits with glued lists

On today's main this is **not reproducible as a defect** once the glued list is swept. Main's #1932 counts argument groups, and the port counts a glued list as one group. As a result, `member this.P with get[i] j = 1` gets FS1184 and `set[i] j v` gets FS1185, as FCS reports.

Evidence: I extended main's differential grid `parser_diff_accessor_rules`. It now has the heads `member t.P[a]` and `static member P[a]`, the groups `[a]`, `[a] b`, `[a] b c` and `[a][b]`, and `[a]` in `PAIR_GROUPS`. The grid passes against FCS. Under mutation C below, where a glued list is not counted, it fails on cells such as `member t.P with get[a] b = e`.

### Night's extra: `member this.Item[i] with get() = 1`

Covered: see "Does the commit's argument still hold" above. It now gets FS0554, as FCS rejects it.

## Recovery check, and a fault it found

The new test `parser_diff_glued_brack_pat_grid::glued_brack_pattern_recovery_loses_no_declaration` checks recovery as the brief describes:

- **Sources:** every head with each of `[b]`, `[b; c]` and `[|b|]`, each whole and cut short after the `[` and after the pattern, deduplicated by text.
- **Surroundings:** the source is placed first, then after a `let`, then before a stray `;` line, then before `do ()`.
- **Grading:** a declaration (unit) that FCS keeps must not be lost. The first declaration is graded; the header unit is left out.
- **Accepted sources:** every source FCS accepts is held to FCS's verdict and to its normalised tree.

Results:

- The base file `glued_brack_pat_recovery.base.txt` was generated over main's parser with `tools/cst-grid-base.sh`. I added the test to its filter list. It has 16 lines: the `[|b|]` member cases that main loses.
- The port's manifest `glued_brack_pat_recovery.txt` has **0** losses. None of the known gaps #2091, #2094, #2095 or #2096 appeared in this grid, so there was nothing to count separately.

**The check found a regression in the first port, and the fix reaches beyond glued lists.** Take

```
type T() =
    member this.M[b]
let after = 2
```

FCS and main both keep `let after`, but the first port lost it: it became a class `let`. The cause is in `parse_member_defn_at` (`decls_member.rs`). A regular member whose `=` is missing opens no right-hand-side block, yet it reported that it had opened one. The type body's terminator then consumed the type body's own `OBLOCKEND`.

- On main this already happened to spaced and paren heads cut short at the end of a line (`member this.M x`, `member this.M (x)`, bare `member this.`). With glued lists parsed, the glued heads reach the same path.
- **Fix:** when there is no `=`, the member returns `true` ("left no RHS-close for the caller").
- My first attempt used `!opened_block` from `parse_let_equals_rhs`. That was too broad. It changed `member _.M = 1; member _.N = 2` and failed `parser_diff_ast_ranges::diff_ast_ranges_generated_type_decl_tails` and `parser_diff_bare_member_grid` ("known now agree"). I narrowed it to "no `=` at the cursor", and both of those now pass.

This is a second change beyond the overnight commit's one claim. I kept it because without it the port regresses recovery against main on glued heads. **A reviewer should decide whether it belongs in this change or a separate one.**

## Manifests that moved, and why

Every movement is toward FCS.

- `crates/cst/tests/manifests/parser_corpus.txt`: `quotes/test.fsx` no longer has errors (it uses glued list heads).
- `parser_corpus_diff.txt`:
  - RelaxWhitespace2: 344 → 345/346.
  - `quotes/test.fsx`: removed, now exact.
  - "Object - Class 06/07": outside-damage 1/1/3 → 2/2/3.
  - "Object - Class 08/09": → exact 2/2/3.
  - "Member 12": → exact 1/1/3.
  - "Member 13": → exact 2/2/4.
  - The Class and Member lines come from the terminator fix. Those files are `member this.` or a bare `member` with no `=`.
- `print_roundtrip_corpus.txt`: `quotes/test.fsx` moves from `parse errors` to `kept=314 dropped=583`, because the file now parses. This file conflicted in the cherry-pick: I took main's version and regenerated it.
- `recovery_sweep.txt`:
  - `ParamArrayInSignatures.fsx@391`: outside-damage → exact 1/1/2 (from the overnight change).
  - `InRefParam_ExplicitInAttribute.fs@148`: outside-damage 4/4/7 → exact 5/5/7 (from the terminator fix).
- `nested_module_scope.txt`: 404 lines removed and 172 added.
  - The removed lines include all 256 "ours in nowhere" losses, which are gone, and no loss was added.
  - The added lines are placement only: ours in O/M where FCS has A/O. They are on the cells `type T = member|default|override|static member`, a bare member keyword with no `=`, where the type body now closes where FCS closes it, but the next declaration is placed differently.
  - **28 keys that agreed in placement before now diverge in placement.** Its base check (`check_no_worse_than_base`) passes, but a reviewer should look at these.
- `crates/sema/tests/manifests/infer_corpus_dump.txt`: see P1.

All runs were on Linux. None of the moves is a platform difference: each one is explained above by a parser change.

## Conflicts in the cherry-pick, and how I resolved them

- `crates/cst/src/parser/decls_member.rs`: took main's version (`MemberHead` and FS0554), which supersedes the overnight decline. The terminator fix was added afterwards.
- `crates/cst/src/parser/pat.rs`: kept main's `usize` count and the overnight marker change, with a doc comment combining both.
- `crates/cst/tests/manifests/print_roundtrip_corpus.txt`: took main's version and regenerated it.
- `crates/oracle-harness/src/hostile/boundaries.tsv`: kept both main's `parser_diff_dynamic` row and the overnight `glued_brack_pat_grid` row.

The change was rebased twice, both times without conflict: from `a143e35` onto `a349e07` (print-wire #2105 and lsp references #2110), then onto `5041286` (assembly #2123, which touches only assembly, oracle-harness, msbuild tests and CI detection).

## Commands run, with results

All commands were run through `nix develop --command`. Tests were run under `setpriv --bounding-set=-dac_override,-dac_read_search`.

**While porting:**

- Targeted runs of the glued grid, `parser_diff_accessor_rules::` and `patterns::` unit tests: iterated until green.
- `bash tools/ci/cst-grid-base.sh`:
  - The first run wrote no glued base, because main's parser fails the grid's FCS-accepted assertion before reaching the base check. I reordered the test so the base check runs first, and the rerun wrote it.
  - The script also rewrote 7 other `*.base.txt` files into much smaller ones. I reverted those as outside this change. **They may be stale on main**, which someone should check.
- The first full `cargo test -p borzoi-cst` with the broad terminator fix: 4141 passed, 3 failed (`diff_ast_ranges_generated_type_decl_tails`, `parser_diff_bare_member_grid`, and `nested_module_scope`'s manifest). The narrowed fix and the regenerated manifest fixed all three.
- `bash tools/ci/corpus-sweeps.sh cst sema` before regenerating: the steps parser-corpus-diff, print-roundtrip, recovery and infer-corpus-dump failed, and all others passed (infer-extension-damage reported 0 violations). I regenerated the manifests with `BORZOI_UPDATE_MANIFESTS=1` after explaining each line, and the reruns pass.

**Full gate on `a143e35`, all green:**

- `cargo fmt --check`
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- `cargo clippy -p borzoi-cst --lib -- -D warnings`
- `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst -p borzoi-oracle-harness`, and the featureless `cargo doc -p borzoi-cst`
- `cargo test -p borzoi-cst -p borzoi-sema -p borzoi-print`: the cst integration binary had 4144 passed; the sema integration binary had 1923 passed; everything else passed with 0 failed.

**After the rebase onto `a349e07`, all green:**

- `cargo fmt --check`
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- `cargo clippy -p borzoi-cst --lib -- -D warnings`
- `cargo test -p borzoi-cst -p borzoi-sema -p borzoi-print`: cst all 4169 passed, sema all 1923 passed, 0 failed anywhere.
- `bash tools/ci/corpus-sweeps.sh cst sema`: every step passed, except that the combined run hit the 2-hour background limit during its last step, `sema infer-extension-damage`. I reran that step alone, and it passed: 82403 cases, 0 violations.

**After the second rebase onto `5041286` (the final head `a4db3e5`), all green:**

- `cargo fmt --check`
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- `cargo clippy -p borzoi-cst --lib -- -D warnings`
- `cargo test -p borzoi-cst -p borzoi-sema -p borzoi-print`: cst all 4169 passed, sema lib 370 passed, print 55 + 5 passed. A container restart cut this run off before sema's integration binary, so I reran `cargo test -p borzoi-sema --test all` on its own: 1923 passed, 0 failed.

I did not rerun the corpus sweeps after the second rebase. #2123 touches neither `cst` nor `sema`.

## Mutations

Each mutation was applied to the product code, the named tests were run, and the code was restored.

- **A.** Drop `HighPrecedenceBrackApp` from `is_adjacent_app_marker`, which undoes the port.
  - Failing unit tests: `glued_list_arg_after_head_name_parses_as_spaced`, `glued_list_arg_grid_matches_spaced_form`, `property_name_with_glued_list_before_accessor_is_refused`.
  - Failing grids: `glued_brack_pattern_grid`, `glued_brack_pattern_recovery_loses_no_declaration`, `diff_every_property_with_accessors`.
- **B.** Undo the terminator fix (`!has_equals` → `false`).
  - Failing test: `glued_brack_pattern_recovery_loses_no_declaration`, which lists the losses, for example `type T() =⏎    member this.M[b] | let | loses Let \`let after = 2\``, and `… | do | loses Expr \`do ()\``.
- **C.** Don't count a glued list as an argument group in `sweep_curried_arg_pats`.
  - Failing tests: `diff_every_property_with_accessors` (cells such as `member t.P with get[a] b = e`), `glued_brack_pattern_grid`, `glued_brack_pattern_recovery_loses_no_declaration`.

## Not checked

- `cargo test -p borzoi` (the lsp crate) and `tools/ci/project-corpus-gate.sh`: the brief does not require them here.
- Platform differences in manifests between Linux and macOS: I ran on Linux only, and none is suspected.
- `let foo#[b]` from the issue: left to #1059.
- Lambda heads (`fun x[b] -> …`): not in the grid, and not changed.
- The 5 unexplained bindings among the 14 added to sema's incompleteness census (P1). The census is not an exact-manifest line.

## Worth a reviewer's attention

1. The terminator fix in `parse_member_defn_at`, which goes beyond the overnight change's one claim (see "Recovery check").
2. `nested_module_scope.txt`: 28 newly placement-divergent cells, offset by 256 removed losses.
3. The other `*.base.txt` files, which `tools/cst-grid-base.sh` regenerates much smaller on main.
