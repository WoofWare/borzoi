# `agrees`: tell a library's types of one name apart in the grids

Branch `claude/grids-tell-apart-types-of-one-name`, commit `a53d8f3e6`, one commit on `origin/main` `71dcd6d9b`. Tests only.

## In short

- **No existing grid hid a wrong answer on `main`.** All the grids that use the shared comparison still pass with the stricter version, and no manifest moved. So there's nothing to pin.
- `agrees` (in `unmodelled_contributor_grid.rs`) used to compare the assembly and the full name. For a library's declaration it now also wants:
  - **the same kind:** type, module, member or union case;
  - **for a type or a module, the same place** in the library's source (file, line and columns), and at least as many type parameters in F#'s count as the metadata has. If either side has no place, the numbers have to be equal;
  - **for a constructor, a member or a union case,** the same type around it, by its whole path of compiled names (``Event`2``). Two declarations of one namespace never share a compiled name.
- `name_env_grid::names_exactly` is gone. Its two callers use `agrees`, which now checks more than it did.

## What it doesn't cover

- **Units in the number of parameters:** `main`'s reader doesn't count them, so here the place tells such types apart. #2207 goes on top of this and compares F#'s number exactly wherever the reader knows it.
- **Overloads** of one member. `own_module_names_grid::names` tells those apart by the documentation id.
- **The LSP tests' own `agrees`** (`alias_resolve_through_diff.rs`), a separate function. It already compares the kind and the number of parameters, but not the place. I left it.

## How I know

- **New test, `a_record_agrees_with_one_declaration_of_its_name`:** for 13 uses of `List`, `Event`, `Choice`, `Task`, `Task.Factory` and a type beside its module, it takes F#'s record and everything in the environment with that full name. Exactly one may agree. It asks twice, with and without the place.
- **Each part undone on its own** makes that test fail: the kind, the compiled name of the type around it, the place, and the number of parameters.
- I gave this one no subagent: it's a comparison in tests, and the two checks above cover it.

## Checks

| Check | Result |
|---|---|
| `cargo fmt --check`, clippy on the workspace, featureless clippy (assembly, sema), strict rustdoc | pass |
| Sema tests | 381 + 1,961 pass |

- Left to CI: the other crates' suites, the sweeps and the project check.
- The tests ran in the `gate` profile (optimised, with debug assertions).
- `main` has since gained four commits (#2593, #2595, #2598 and #2586). The branch merges with them cleanly, but I haven't run them together.
