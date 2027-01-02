# `agrees`: tell a library's types of one name apart in the grids

Branch `claude/grids-tell-apart-types-of-one-name`, commit `19d26774c`, one commit on `origin/main` `e0bbff82b`. Tests only. This replaces `06f26224e`, with both findings of Codex's round 4 fixed.

## In short

- **No existing grid hid a wrong answer on `main`.** All the grids that use the shared comparison pass with the stricter version, and no manifest moved. So there's nothing to pin.
- `agrees` (in `unmodelled_contributor_grid.rs`) used to compare the assembly and the full name. For a library's declaration it now also wants:
  - **the same kind:** type, module, member or union case;
  - **for a type or a module, the same number of type parameters,** and the same place in the library's source (file, line and columns) if both sides know it;
  - **for whatever is declared inside something** (a constructor, a member, a union case, a nested type or module), the same path of types and modules around it, each by its compiled name (``Event`2``) and its number of type parameters;
  - **for a member, the same documentation id,** which tells overloads apart. Where F# gives none (a field, an F# event), ours has to be the only member of its name.
- `name_env_grid::names_exactly` is gone. Its two callers use `agrees`, which now checks more than it did.

## The two findings of round 4

- **Two overloads in a nested type both agreed.** Now `own_module_names_grid::is_the_very_member` is part of `agrees`, for every member. No grid lost a right answer to it.
- **Nested types never got the made-up place in the test.** Now every type has it, all the way down, and the test checks that none is left without.

## The two findings of round 3

- **Numbers were taken off a member's name too,** so a property ``Foo`1`` agreed with `Foo`. Now no name is taken apart. F# writes the types around a declaration by their F# names or by their compiled ones, so the comparison makes both spellings and wants one of them exactly.
- **The test only counted that one declaration agreed.** Now each probe has the documentation id of the one it expects, written by hand. (Since round 4, `agrees` uses our id and F#'s for members, but never the expected one.) Nothing else in that namespace may agree, whatever its name is.

## The finding of round 2

`A<T>.B` and `A.B<T>` in a C# library were taken for each other. Now one rule covers everything that is declared inside something, as you asked.

It also showed the opposite mistake: F# writes the first one's full name as ``A`1.B``, so a right answer about it could never have agreed.

## The two findings of round 1

- **A larger count of F#'s agreed with ours.** Now the two have to be equal.
- **A count that F# couldn't give was read as zero.** Now nothing agrees then.
- **No use needs an exception for units.** I logged every use in the grids where F#'s count is the larger one: there are none outside the comparison's own test, where the counts are meant to differ. So there's no list of types. #2207 replaces our count with F#'s own, units included.

## What it doesn't cover

- **A type with units:** `main`'s reader doesn't count them, so until #2207 a right answer about one would fail a grid. No grid has such a use today.
- **The LSP tests' own `agrees`** (`alias_resolve_through_diff.rs`), a separate function. It already compares the kind and the number of parameters, but not the place. I left it.

## How I know

- **New test, `a_record_agrees_with_one_declaration_of_its_name`,** with 21 uses: `List`, `Event`, `Choice`, `Task`, `Task.Factory`, a type beside its module, the nested C# types `A<T>.B`, `A.B<T>`, `A<T>.C<U>` and `A.C<T, U>`, two overloads of a method in `A<T>.B`, and the properties `Foo` and ``Foo`1``. Of everything in that namespace, only the expected one may agree:
  - with F#'s record as it is, and without its place;
  - with every declaration at one place.
- None may agree if the record has no number, another place, or around it another compiled name or one more parameter.
- **Each of eleven parts undone on its own** makes that test fail, all on this version: a larger count, a missing count, the kind, the place, the name and the number of the type around it, the path around a nested type, the spelling by compiled names, taking numbers off every part of a name, the documentation id, and the place of nested types.

## Checks

| Check | Result |
|---|---|
| `cargo fmt --check`, clippy on the workspace, featureless clippy (sema), strict rustdoc | pass |
| The sema tests that use the comparison or one of the two fixtures that I added types to, with their groups | 632 pass |

- The full sema tests passed on `a53d8f3e6` (381 + 1,961), before the review rounds. I didn't run them again, to save quota.
- Left to CI: those, the other crates' suites, the sweeps and the project check.
- `main` has since gained two parser changes (#2626 and #2627). The branch merges with them cleanly, but I haven't run them together.
- The tests ran in the `gate` profile (optimised, with debug assertions).

## The three on top

Paused until the quota resets. Each of their reports says at the top where it stands. `2207` is on the older `a53d8f3e6`, so it needs a rebase.
