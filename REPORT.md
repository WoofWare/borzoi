# `agrees`: tell a library's types of one name apart in the grids

Branch `claude/grids-tell-apart-types-of-one-name`, commit `393001e22`, one commit on `origin/main` `9536cf3ad`. Tests only. This replaces `a53d8f3e6`, with both findings of Codex's round 1 fixed.

## In short

- **No existing grid hid a wrong answer on `main`.** All the grids that use the shared comparison pass with the stricter version, and no manifest moved. So there's nothing to pin.
- `agrees` (in `unmodelled_contributor_grid.rs`) used to compare the assembly and the full name. For a library's declaration it now also wants:
  - **the same kind:** type, module, member or union case;
  - **for a type or a module, the same number of type parameters,** and the same place in the library's source (file, line and columns) if both sides know it;
  - **for a constructor, a member or a union case,** the same type around it, by its whole path of compiled names (``Event`2``) and their numbers.
- `name_env_grid::names_exactly` is gone. Its two callers use `agrees`, which now checks more than it did.

## The two findings of round 1

- **A larger count of F#'s agreed with ours.** Now the two have to be equal.
- **A count that F# couldn't give was read as zero.** Now nothing agrees then.
- **No use needs an exception for units.** I logged every use in the grids where F#'s count is the larger one: there are none outside the comparison's own test, where the counts are meant to differ. So there's no list of types. #2207 replaces our count with F#'s own, units included.

## What it doesn't cover

- **A type with units:** `main`'s reader doesn't count them, so until #2207 a right answer about one would fail a grid. No grid has such a use today.
- **Overloads** of one member. `own_module_names_grid::names` tells those apart by the documentation id.
- **The LSP tests' own `agrees`** (`alias_resolve_through_diff.rs`), a separate function. It already compares the kind and the number of parameters, but not the place. I left it.

## How I know

- **New test, `a_record_agrees_with_one_declaration_of_its_name`:** for 13 uses of `List`, `Event`, `Choice`, `Task`, `Task.Factory` and a type beside its module, it takes F#'s record and everything in the environment with that full name. Exactly one may agree:
  - with the record as it is, and without its place;
  - with every declaration at one place (the first finding).
- None may agree if the record has no number (the second finding), another place, or around it another compiled name or one more parameter.
- **Each part undone on its own** makes that test fail: a larger count, a missing count, the kind, the place, and the name and the number of the type around it.

## Checks

| Check | Result |
|---|---|
| `cargo fmt --check`, clippy on the workspace, featureless clippy (sema), strict rustdoc | pass |
| The sema tests that use the comparison, and their groups | 75 pass |

- The full sema tests passed on `a53d8f3e6` (381 + 1,961). I didn't run them again, to save quota.
- Left to CI: those, the other crates' suites, the sweeps and the project check.
- The tests ran in the `gate` profile (optimised, with debug assertions).

## The three on top

Paused until the quota resets. Each of their reports says at the top where it stands. `2207` is on the older `a53d8f3e6`, so it needs a rebase.
