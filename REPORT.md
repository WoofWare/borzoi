# Report: port of `e6a59ece3` (#52)

- **Commit:** `4f56f6afede591dd2ffea138f35df6096cd1247e` on `claude/renamed-module-method-extension-52`, one commit on `origin/main` at `1460b3c5`.
- **Result:** ported unchanged. Every check asked for passed. **No manifest moved** and none was regenerated.
- `main` has since gained `7e422d8e` (print) and `a0214836` (fcs-dump). Neither touches this change's files. I did not rebase or test on them.

## Conflicts

None. `docs/fcs-divergences.md` was auto-merged. The cherry-pick's added and removed lines are identical to the original commit's. Only the commit message is new.

## Agreement with the landed 1406 change (`a756e0c4`)

The two set `Augmentation::Possible` in cases that cannot overlap:

- 1406 acts in `rebuild_module_member_list`, reached through `apply_module_member_projection`, which runs only under `if authoritative`.
- This change acts in `project_fsharp_members` under `il_heuristic`, which is true only for `FSharpReading::Heuristic`, that is, an F# image that is not `authoritative`.

So 1406 covers "the signature data is usable, but its vals disagree", and this covers "the signature data is not usable". Neither can overwrite the other. The merged comments and docs state both cases.

## Does it only ever decline more, and only on unreadable signature data?

### By reading the code

`No` became `Possible` in one match arm. Every reader of the flag:

- `presence`: `Present` becomes `Uncertain`, never `Absent`. All three callers (`static_lookup`, `open_static_entries`, `qualified_path_occupied`) then keep the name occupied without a target, so no lower-priority reading is let through.
- `function_ty::use_checks`: refuses any method that isn't `No`.
- `augmentation_member_names`: gains names that may shadow, which declines more.
- `extension_custom_operations`: no effect, as an assembly in this state already makes that list incomplete.
- `display.rs` and hover: treat `No` and `Possible` alike.

### By measuring

A throwaway test (not committed) read 47 F# DLLs: several FSharp.Core versions, one FSharp.Compiler.Service, FsCheck, FSharp.SystemTextJson, the SDKs' F# tools and the repo's fixtures. Each was read as shipped, and again with its signature resource renamed so that it isn't found. It dumped every method's flag, `static_lookup` of its name, and `open_static_entries`. I ran it with and without the product change and compared line by line.

| DLLs | lines | changed |
|---|---|---|
| signature data read: 46 as shipped, 2 "hidden" (`fsc.dll`, `fsi.dll`) | 342,960 | **0** |
| not read, as shipped: 1 (`TestProject.dll`, no renamed method) | 16 | 0 |
| not read, signature hidden: 45 | 342,156 | see below |

The only changes in the last row:

- 12,317 flags, `No -> Possible`, each on a renamed module method with no dot in its compiled name;
- 12,219 `static_lookup` answers, `Resolved -> Uncertain`;
- 12,219 `open_static_entries` answers, `Some -> None`.

Nothing went the other way, and no answer changed to a different target.

### Two qualifications

- "Cannot be read" is slightly too narrow. The condition is "not authoritative", so it also covers `fsc --standalone` images and images where some pickled row can't be matched to the IL. That is the same condition the existing dotted-name rule uses. None of the 47 DLLs is a `--standalone` image as far as I know, so that case rests on the code reading.
- The cost is real. By the pickles, 198 of the 12,317 methods are extension members (such as `LazyExtensions.Force`, `CommonExtensions.AsyncRead`). The other 12,119 are ordinary functions whose lookups were right and now decline. That is the trade the original commit chose and stated.

## Mutation

I removed the new match arm (`_ if projected.source_name.is_some() => ...`) in a separate worktree:

- `ecma335_assembly::tests::renamed_module_method_without_a_pickle_is_possibly_an_augmentation` **failed**: `left: No, right: Possible`. The other 590 lib tests passed.
- `extension_visibility_matrix::renamed_augmentation_without_a_pickle_defers` **failed**: `left: Resolved(MemberIndex(2)), right: Uncertain`. The FCS matrix test beside it passed.

The branch itself was never mutated.

## Commands and results

Tests ran as `nix develop --command setpriv --bounding-set=-dac_override,-dac_read_search cargo test ...`; the sweeps ran as `setpriv ... bash tools/ci/corpus-sweeps.sh STEP`. No check of the unmutated change failed at any point.

| Command | Result |
|---|---|
| `cargo fmt --check` | clean |
| `cargo test -p borzoi-assembly` | lib 591 passed; `all` 493 passed, 6 ignored |
| `cargo test -p borzoi-sema --lib` | 370 passed |
| `cargo test -p borzoi-sema --test all -- extension_visibility_matrix::` | 2 passed |
| `cargo test -p borzoi-sema --test all -- assembly_ case_ resolve_ extension_ active_pattern` | 1288 passed, 11 ignored |
| `corpus-sweeps.sh resolve-corpus` | passed, manifest unmoved |
| `corpus-sweeps.sh infer-corpus-diff` | passed, manifest unmoved |
| `corpus-sweeps.sh infer-corpus-dump` | passed, manifest unmoved |
| `cargo test -p borzoi-sema --test all -- --ignored fold_field_census::` | 1 passed, manifest unmoved |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `cargo clippy -p borzoi-assembly --lib -- -D warnings`, and `-p borzoi-sema` | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-assembly -p borzoi-sema` | clean |
| the same without `--all-features`, one crate at a time | clean |

## Not checked

- The rest of the `borzoi-sema` integration suite, and the other sema sweeps (`attr-resolution`, `silent-region`, `auto-open-member`, `infer-incremental`'s corpus sample, `infer-extension-damage`).
- The `borzoi` (LSP) tests and sweeps, and `project-corpus-gate.sh`. AGENTS.md asks for the gate before a push that could move LSP answers.
- `projection_skip_sweep` and the other ignored `borzoi-assembly` tests.
- macOS. Everything ran on Linux.
- No Codex review was run, as asked.

## For the reviewer

- The corpus sweeps staying still is weak evidence for this change, as I know of no library in them with unusable signature data. The 47-DLL comparison is the evidence that counts.
- As the original commit said, the ticket's own example gives no wrong answer end to end: `resolve_file` already declined on it. The wrong commitment shown is `static_lookup`'s. The sema test's last assertion (`our_resolved(...) == None`) should therefore hold without the fix too; the assertion before it is the one that catches the mutation. I did not look for another source program that does reach a wrong answer.
- The requested `Co-Authored-By` line had a full-width `＠` in the address. I used an ordinary `@`.

## Appendix: the throwaway test

It was `crates/sema/tests/all/zz_scratch.rs`, with a `mod` line in `main.rs`.

```rust
//! Scratch differential (never committed): what the projection and the env's
//! lookups say of every module method, as shipped and with the pickle hidden.
use borzoi_assembly::{Ecma335Assembly, EcmaView, Member};
use borzoi_sema::AssemblyEnv;
use std::fmt::Write as _;

#[test]
#[ignore = "scratch"]
fn dump() {
    let list = std::fs::read_to_string(std::env::var("SCRATCH_DLLS").unwrap()).unwrap();
    let out = std::env::var("SCRATCH_OUT").unwrap();
    for (n, path) in list.lines().enumerate() {
        for hide in [false, true] {
            let mut bytes = std::fs::read(path).unwrap();
            if hide {
                let needle = b"FSharpSignature";
                let hits: Vec<usize> = bytes
                    .windows(needle.len())
                    .enumerate()
                    .filter(|(_, w)| *w == needle)
                    .map(|(i, _)| i)
                    .collect();
                for i in hits {
                    bytes[i + needle.len() - 1] = b'X';
                }
            }
            let mut s = String::new();
            let view = match Ecma335Assembly::parse(&bytes) {
                Ok(v) => v,
                Err(e) => {
                    println!("{path} hide={hide}: parse {e:?}");
                    continue;
                }
            };
            let Ok((_, skips)) = view.enumerate_type_defs_with_skips() else {
                println!("{path} hide={hide}: enumerate failed");
                continue;
            };
            let unread = skips.fsharp_extension_index_unknowable;
            let env = AssemblyEnv::from_views(&[view]).unwrap();
            let (mut methods, mut renamed) = (0, 0);
            for h in env.all_handles() {
                let e = env.entity(h);
                for (i, m) in e.members.iter().enumerate() {
                    if let Member::Method(m) = m {
                        methods += 1;
                        renamed += usize::from(m.source_name.is_some());
                        writeln!(s, "aug\t{:?}\t{:?}.{}\t{i}\t{}\t{:?}\tdots={}\text={}\t{:?}",
                            e.kind, e.namespace, e.name, m.name, m.source_name,
                            m.name.matches('.').count(), m.is_extension_method, m.augmentation).unwrap();
                        let name = m.source_name.as_deref().unwrap_or(&m.name);
                        writeln!(s, "static\t{:?}.{}\t{i}\t{name}\t{:?}",
                            e.namespace, e.name, env.static_lookup(h, name)).unwrap();
                    }
                }
                for (name, idx) in env.open_static_entries(h) {
                    writeln!(s, "open\t{:?}.{}\t{name}\t{idx:?}", e.namespace, e.name).unwrap();
                }
            }
            println!("{path} hide={hide} unread={unread} methods={methods} renamed={renamed}");
            std::fs::write(format!("{out}/{n:03}-{}-{}.txt",
                if hide { "hidden" } else { "shipped" },
                if unread { "unread" } else { "read" }), s).unwrap();
        }
    }
}
```
