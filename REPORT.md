# Report: #1227, the expand sweeps give MSBuild the value our property table holds

- **Commit:** `56ee6f9` on `claude/expand-held-values-1227`, one commit on `origin/main` `8b90ee6`. It was cherry-picked from `4d6a670d1` (`origin/claude/night/train-msbuild`) onto `a6b183f`, then rebased cleanly. Tests only; no product code changes.
- **`main` had not solved it.** It has no `expand_held`, and its `check_expand_certain_implies_exact` hands MSBuild every property as a body.

## Conflicts and how they were resolved

One file, `tests/all/common/mod.rs`. `main` had rewritten `check_expand_certain_implies_exact`: it now checks a claimed throw expression by expression, and probes names `props` leaves unset. I took `main`'s function and moved all three of its oracle calls to `expand_held`, the probe of an unset name included. The overnight `held_body` (respelling `$` as `%24`, and whitespace as `%20`…) went: see below. The other five files applied cleanly.

## The review's P2: values passed as globals

**The fix.** `Oracle::expand_held` no longer writes values as bodies. Each property goes to MSBuild as a **global property** of the evaluation, through the existing `project` op:
- in the editable `Project` at no path, the evaluation the `expand` op makes;
- the stub is `<Project><PropertyGroup><_ExpandResult>…</_ExpandResult></PropertyGroup></Project>`, with the value under test as element text, escaped as the oracle's `escapeText` escapes it;
- no change to the F# oracle.

A global is held in the escaped domain as given, as `PropertyMap::insert` holds a value. MSBuild neither evaluates it nor adjusts it as a path before the expression reads it. That also makes both overnight respellings unnecessary: `$` is text in a global, and a value of XML whitespace is never a body to collapse.

**It's real on the port.** With the overnight method put back, `a_held_path_is_read_unadjusted` fails on the review's own case: `V = .\$(X)`, `$(V.Contains('/'))`, MSBuild gives `True` (the body is adjusted to `./$(X)`), where the held value gives `False`. The test pins that difference both ways, for `.\$(X)` and for `.\a` (Unix only for the body side).

**The rest of the class: what it does and doesn't catch.**
- `held_values_are_graded_as_the_table_holds_them` runs every value of up to three pieces from `. .. \ / a $(X) %24 ␠` (585 values) under five reads that see separators, escapes and `$` (`$(V)`, `Contains('/')`, `IndexOf('\')`, `Length`, `Replace('\', '_')`): **2925 reads, 1667 exact, 1258 partial**. Each is put through `check_expand_certain_implies_exact`, the check every expand sweep runs.
- **But it does not catch the path class today.** I found that `substitute` declines every member call on a value holding a `\`, so no read it commits is one the path adjustment moves. Its plain `$(V)` commits, and MSBuild then adjusts the result (`.\a` reads `./a`), as `substitute` does. So the grid passes under the old method too. It holds the contract for the day the evaluator commits more.
- Its other count, 459 exact reads that writing the value as a body moves, is the `$`-expansion difference, the overnight change's own class.
- `a_held_path_is_read_unadjusted` is the test that has teeth for the path class.

## Mutations

| Mutation | Caught by |
|---|---|
| `expand_held` writing bodies, `$` respelt `%24` (the overnight method) | `a_held_path_is_read_unadjusted` (`True` against `False`); the grid passes, as above |

Not tried: sending `check_expand_certain_implies_exact` back to `expand`. The overnight report says that fails `path_split_sweep` with 72 violations.

## Commands run

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. `git worktree add … -b claude/expand-held-values-1227 origin/main`, pushed empty; `git cherry-pick 4d6a670d1`: the conflict above.
2. Rebased onto `8b90ee6`: clean.
3. `cargo test -p borzoi-msbuild --test all -- property_expr_diff::a_held property_expr_diff::held_values`:
   - 1st: `a_held_path_is_read_unadjusted` failed, because my first version required `substitute` to commit on `Contains` and `IndexOf`, which it declines for a value holding `\`;
   - after narrowing the test to "agree wherever we commit, and commit on `$(V)`": 4 passed.
4. The mutation above.
5. `cargo test -p borzoi-msbuild --test all -- property_expr_diff:: version_to_string_diff:: path_split_diff:: deep_nesting:: sdk_chain_expression_census::`: 39 passed (2 ignored). The two hostile manifests the overnight commit moved match unchanged under the globals method.
6. The gate on `56ee6f9`:
   - `cargo fmt --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings` and `cargo clippy -p borzoi-msbuild --lib -- -D warnings`: clean;
   - `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-msbuild`: clean;
   - `cargo test -p borzoi-msbuild`: 1660 unit and 454 integration tests passed (45 ignored).

## Not checked

- The ignored soaks of these groups, and `bash tools/ci/corpus-sweeps.sh msbuild`.
- `rejection_generative_diff.rs` and the `eval` op keep their body-written properties, as the overnight commit left them. `eval` has the same blind spot.
