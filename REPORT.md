# Report: #2114, review round 2 (interfaces, and every other kind before the dot)

- **Branch:** `claude/static-overloads-elsewhere-decline-2114`, one commit, `9dde7fa`, on 2114c's `a205af2` (PR #2181's head, with the coordinator's two edits).
- **Started from:** `refs/reviews/claude/static-overloads-elsewhere-decline-2114/2`, whose head is `2dfdc81`. I amended that commit and kept its credit lines (Opus 5.5 and 5.6).
- **Answers:** round 2's one finding (P2): an interface's parents are not in `base_chain`.

## 1. The rule

`own_static_is_the_whole_group` takes interfaces out before `base_chain`. An interface's own static is the whole answer only when both hold:

- it lists no parent interface (`entity.interfaces.is_empty()`);
- the name is none of `Object`'s (`is_object_method_name`), because FCS's lookup in an interface also reaches `Object`'s members.

Otherwise it declines. `interface_member_chain` was not needed: the simple test covers every interface cell the grid plants.

The `Object`-name clause has no cell of its own, since the grid's probes all name `Tail`. It is the cautious side.

## 2. Inference

`method_group` already returns `None` for any **static** call on an interface (`static_method_group` → `method_group`, first branch). So inference never named `IDerived.Tail`, and the grid confirms it: before the fix every wrong answer was the resolver's, and inference had none.

## 3. The grid: `KindCell`s

`static_overload_grid` gains 53 calls. Each kind cell writes out its whole declaration, with type names of its own, and is called from a top-level module. Both surfaces are gated.

| Cells | Declares | FCS binds | Resolver | Inference |
|---|---|---|---|---|
| `Ki0m`, `Ki0p`, `Ki0f` | interface, no parent; own method / property / field | own | commit | method: decline; read: decline |
| `Ki1m`, `Ki1p`, `Ki1f`, `Ki1pp` | one parent with `Tail(string)` (or a property); own method / property / field / property | `("abc")`: **the parent's**; otherwise own | decline (before the fix, `Ki1m ("abc")` was **wrong**) | decline |
| `Ki2m`, `Ki2bm` | two parents, the first or the second with `Tail(string)` | `("abc")`: **that parent's** | decline (before: **wrong**) | decline |
| `Kiggm`, `Kiggp` | a parent's parent with `Tail(string)`, the parent empty | `("abc")`: **the grandparent's** | decline (before: **wrong**) | decline |
| `Kiurm`, `Kiurp` | a parent with an unrelated `Other()` | own | decline (conservative) | decline |
| `Kcim`, `Kcip`, `Kcif`, `Kcipp` | a class implementing an interface with `Tail(string)` (or a property) | own; `Kcim ("abc")` is an **error** | commit | method: commit; read: decline |
| `Ksim` | a struct implementing such an interface | own; `("abc")` an error | commit | commit |

Before the fix, 4 calls were wrong: `Ki1m`, `Ki2m`, `Ki2bm` and `Kiggm`, each with `("abc")`. All were the resolver's. With the fix there are none, so undoing the fix is itself the mutation check.

## 4. Every other kind of type before the dot

| Kind | Where F# looks for `T.Name` | Does `base_chain` hold all of that? | Cell |
|---|---|---|---|
| **class implementing an interface** | the class and its base classes; **not** the interfaces | yes: the interfaces are not FCS's to look in for a static | `Kcim ("abc")` is an FCS error, not the interface's `Tail(string)`; `Kcim (1)`, `Kcip`, `Kcif`, `Kcipp` bind own |
| **interface** | the interface, its parent interfaces transitively, and `Object` | **no**: parents are in `interfaces`, not `base_type`. Now handled by the rule above | `Ki*` |
| **struct** | the struct, `ValueType`, `Object` (and not its interfaces: `Ksim`) | yes: `base_type` is `System.ValueType`, whose base is `Object`. `ValueType`'s `Equals`/`GetHashCode`/`ToString` make an `Object`-named static decline | `Ksm`, `Ksp`, `Ksim`: own, commit |
| **enum** | the enum's cases (static fields); `Enum`, `ValueType` and `Object` above | yes (`Enum` → `ValueType` → `Object`). A case is a field, which stands alone | `Ken` (C#), `Kfen` (F#): own, commit |
| **delegate** | `MulticastDelegate`, `Delegate`, `Object`; the delegate itself declares no static | n/a: neither C# nor F# lets a delegate declare a static, so there is no own static to commit | none possible |
| **F# record** | the record's compiled class, base `Object` | yes | `Krm`, `Krp`: own, commit |
| **F# union** | the union's compiled class, base `Object` (its case classes are nested types, not members) | yes | `Kum`, `Kup`: own, commit |
| **F# exception** | nowhere: `E.Tail` does not name the exception's class (F# compiles `exception E` to a class F# code cannot name), and FCS reports an error | n/a | `Kxm`: FCS error, binding nothing; the resolver declines; inference commits `KXxm`, graded "commit (ill-typed)" |
| **F# abbreviation** | the abbreviated type and its bases | the walk resolves through the abbreviation to the target and applies the same rule there | `Kam`: own, commit (agrees); `Kabm`: target's base has `Tail(string)`, so it declines, and FCS binds the base's for `("abc")` |
| **generic type at an instantiation** (`G<int>.Tail`) | the instantiated type and its bases | n/a: neither the resolver nor inference commits at a type application, and `base_chain` treats a generic base as `Incomplete` anyway | `Kgm`, `Kggm`, `Kgim`, `Kgnm` (C#), `Kfgm` (F#): all decline on both surfaces |

## Cost

Every step was run under `nix develop --command`, with tests under `setpriv --bounding-set=-dac_override,-dac_read_search`, on `9dde7fa`. Every step exited 0:

| Step | Result | Time |
|---|---|---|
| `cargo fmt --check` | pass | 11s |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass | 39s |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | pass | 5s |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-sema` | pass | 5s |
| the same doc check without `--all-features` | pass | 3s |
| `cargo test -p borzoi-sema --no-fail-fast` (the grid included) | pass | 2086s |
| `cargo test -p borzoi --no-fail-fast` | pass | 1170s |
| `cargo test -p borzoi-corpus-diff --lib` | pass | 32s |
| `bash tools/ci/corpus-sweeps.sh sema lsp` | pass: no manifest moved | 2579s |
| `bash tools/ci/project-corpus-gate.sh` | pass | 326s |

The cost on both corpora is unchanged from round 1. The interface rule costs nothing on either corpus.

- **Sema's FCS corpus (the `sema` and `lsp` sweeps):** every exact manifest held. `infer-diff` reports 621 expressions and 931 binders agreeing, with 0 divergences.
- **Project corpus:** 8244 assembly and 18489 project matches, with 0 divergences. That is the same as `74fcacc`: the 4 `RuntimeHelpers.GetHashCode` answers given up in round 1 (pinned in `crates/corpus-diff/manifests/project_corpus.txt`), and nothing more. The handler probes report 0 divergences.

**`origin/main`** has moved to `f73b2e6`. This branch stays on `a205af2`, because PR #2181 (2114c) has not merged and this commit stacks on it, as the directive asked. It will need a rebase once #2181 lands.

## Worth knowing

- **`Kxm`:** inference commits `KXxm.Tail` where FCS reports an error and binds nothing. The grid counts that as "commit (ill-typed)", as it does for every ill-typed call. A reviewer may want that looked at on its own.
- **Interfaces with a parent that declares nothing of the name** (`Kiur*`) decline, though FCS binds the interface's own. Taking those back would need `interface_member_chain` and a member check over the whole DAG; I kept the simple rule.
- **2114b** is ported onto the earlier 2114 (`9d20f4a`, not pushed). Its sema tests passed before I stopped its gate for this. It will be rebased onto this commit next.

## Not run

Codex (BRIEF.md).
