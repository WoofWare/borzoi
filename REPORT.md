# `agrees`: tell a library's types of one name apart in the grids

Branch `claude/grids-tell-apart-types-of-one-name`, commit `f1afa2efb`, one commit on `origin/main` `2142bee41`. Tests only. This replaces `393001e22`, with the finding of Codex's round 2 fixed.

## In short

- **No existing grid hid a wrong answer on `main`.** All the grids that use the shared comparison pass with the stricter version, and no manifest moved. So there's nothing to pin.
- `agrees` (in `unmodelled_contributor_grid.rs`) used to compare the assembly and the full name. For a library's declaration it now also wants:
  - **the same kind:** type, module, member or union case;
  - **for a type or a module, the same number of type parameters,** and the same place in the library's source (file, line and columns) if both sides know it;
  - **for whatever is declared inside something** (a constructor, a member, a union case, a nested type or module), the same path of types and modules around it, each by its compiled name (``Event`2``) and its number of type parameters.
- `name_env_grid::names_exactly` is gone. Its two callers use `agrees`, which now checks more than it did.

## The finding of round 2

`A<T>.B` and `A.B<T>` in a C# library were taken for each other. Now one rule covers everything that is declared inside something, as you asked.

It also showed the opposite mistake: F# writes the first one's full name as ``A`1.B``, so a right answer about it could never have agreed. The names are now compared without those numbers, as the path has them.

## The two findings of round 1

- **A larger count of F#'s agreed with ours.** Now the two have to be equal.
- **A count that F# couldn't give was read as zero.** Now nothing agrees then.
- **No use needs an exception for units.** I logged every use in the grids where F#'s count is the larger one: there are none outside the comparison's own test, where the counts are meant to differ. So there's no list of types. #2207 replaces our count with F#'s own, units included.

## What it doesn't cover

- **A type with units:** `main`'s reader doesn't count them, so until #2207 a right answer about one would fail a grid. No grid has such a use today.
- **Overloads** of one member. `own_module_names_grid::names` tells those apart by the documentation id.
- **The LSP tests' own `agrees`** (`alias_resolve_through_diff.rs`), a separate function. It already compares the kind and the number of parameters, but not the place. I left it.

## How I know

- **New test, `a_record_agrees_with_one_declaration_of_its_name`:** for 17 uses of `List`, `Event`, `Choice`, `Task`, `Task.Factory`, a type beside its module, and the nested C# types `A<T>.B`, `A.B<T>`, `A<T>.C<U>` and `A.C<T, U>`, it takes F#'s record and everything in the environment with that full name. Exactly one may agree:
  - with the record as it is, and without its place;
  - with every declaration at one place (the first finding).
- None may agree if the record has no number (the second finding), another place, or around it another compiled name or one more parameter.
- **Each part undone on its own** makes that test fail: a larger count, a missing count, the kind, the place, the name and the number of the type around it, the path around a nested type, and the numbers in F#'s full name. The last two are new, and I undid them on this version; the others on the one before.

## Checks

| Check | Result |
|---|---|
| `cargo fmt --check`, clippy on the workspace, featureless clippy (sema), strict rustdoc | pass |
| The sema tests that use the comparison or the C# fixture (which has the four new types), with their groups | 626 pass |

- The full sema tests passed on `a53d8f3e6` (381 + 1,961), before both rounds. I didn't run them again, to save quota.
- Left to CI: those, the other crates' suites, the sweeps and the project check.
- The tests ran in the `gate` profile (optimised, with debug assertions).

## The three on top

Paused until the quota resets. Each of their reports says at the top where it stands. `2207` is on the older `a53d8f3e6`, so it needs a rebase.
