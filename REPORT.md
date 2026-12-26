# 2124a: a member with no block of its own (#2137)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for review, with one thing to decide.** Branch `claude/member-without-block-2124a`, one commit,
`138357245`, on `main` at `8b90ee66`. It fixes #2137. No declaration or member that `main` keeps is lost, except the
one named below. In 48 sources of #2137's own grid, one declaration moves out of the module FCS puts it in.

## What it does

```fsharp
type T() =
    member this.M x
let after = 2
```

The member has no `=` yet. We took the end of `T`'s body for the end of a right-hand side that isn't there, so
`T` ran on and `after` was gone. The member parsers now say whether their right-hand side opened a block. The
same mistake misread valid code: in `type T with member _.M = 1; member _.N = 2`, a `let` on the next line
became a member of `T`.

## For you to decide: 48 declarations in the wrong module

```fsharp
module M
module A =
    type T() =
        member this.M x
       let after = 2
let z = 3
```

`main` loses `after`, and we now keep it. But FCS keeps `z` in `A`, as `main` does, and we now put it in `M`. In
`main` it is only there because `T` runs on over everything. The shape is always a line that is right of `type`
and left of `member`.

- **Keep it (my choice, and what the branch does).** `docs/parser-recovery-oracle.md` says a lost declaration is
  a regression, and that placement is pinned but not gated. #2137's grid shows it nowhere else, and the same
  change puts right 90 declarations that `main` has in the wrong module. None of the other sets below has it.
- **Or leave that shape as `main` has it.** That is one more condition, like the one for `type T = member`
  below. `after` would then stay lost in these 48.

I found this only today: my measurements matched declarations by kind and position and didn't look at the module.
They do now, for all the numbers below.

## Against `main`

FCS decides every source. "Worse" counts each declaration or type member that `main` has as FCS does and we have
lost or put in another module. "Better" is the reverse.

| set | verdicts and trees | worse | better |
|---|---|---|---|
| half-typed files (8,897, new) | no change | **0** | 132 |
| every source our `cst` tests send to FCS (205,753) | 12 wrong trees now right | **0** | 256 |
| pairs of class members (27,000) | 270 wrong trees now right, 156 wrong accepts gone | **0** | 56 |
| ways to end a class body's line (gridc) | 118 wrong trees now right | **0** | 6 |
| corpus (6,761 files) | 1 file wrongly rejected, now right | **0** | 6 |
| #2137's grid, with its review's source (1,007) | no change | **1** lost, **48** moved | 609 kept, 90 placed |

**The one lost.** The review's source has a `module B = begin … end` in a `begin … end` body, then `let z = 3`.
We now lose `z`, where `main` loses all of `B`. `main` loses `z` too once the member is complete, or with no
type there. It is the one accepted line of the new grid.

## Two shapes I had to leave out

- **An object expression.** My earlier version carried on past the end of its `with`, and lost 9 declarations in
  the half-typed files. Fixed, and in the grid.
- **`type T = member`, then a line indented past `type`.** Keeping what follows moved 28 declarations that `main`
  places rightly, in a manifest that is already checked in. One condition leaves that shape as `main` has it. The
  price is 128 declarations in the captured sources and 24 in #2137's grid that stay lost, as they are on `main`.

## Moved manifest lines

No line of a checked-in manifest got worse.

| manifest | line | label |
|---|---|---|
| `parser_corpus`, `parser_corpus_diff` | `TestTP/ProvidedTypes.fs` leaves the list of files we reject | now equal to FCS |
| `parser_corpus_diff` | `Expression/Object - Class 08`, `09`; `Member/Member 12`, `13` | now equal to FCS |
| `parser_corpus_diff` | `Expression/Object - Class 06`, `07`: 1 of 3 declarations compared, now 2 | an improvement |
| `recovery_sweep` | `InRefParam_ExplicitInAttribute.fs@148` | now equal to FCS |
| `nested_module_scope` | 256 lines gone, none added | now equal to FCS |
| `print_roundtrip_corpus`, `infer_corpus_dump`, `silent_region_sweep`, `attr_resolution_corpus` | `ProvidedTypes.fs` only: it parses now, so these grade it for the first time | an improvement |

In `silent_region_sweep` that file adds three lines, which count places where we say nothing about a name. They are
new because the file wasn't graded before.

## Checks

I ran the full list on the commit before I rebased it (`a9515342`, on `a6b183f`), then the `cst` part again on
`13835724`. `git range-diff` shows no change between the two but the context of one line in
`tools/cst-grid-base.sh`, where `main` had added a grid too, and the commit message.

| check | on `a9515342` | on `13835724` |
|---|---|---|
| `cargo fmt --check` | pass | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass | pass |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | pass | pass |
| `cargo doc`, both ways, `-D warnings`, for `borzoi-cst` and `borzoi-oracle-harness` | pass | pass |
| `cargo test -p borzoi-cst --lib` | 1,343 pass | 1,351 pass |
| `cargo test -p borzoi-cst --test all` | 4,171 pass | 4,175 pass |
| `cargo test -p borzoi-oracle-harness` | 285 pass | 285 pass |
| `cst`'s 13 corpus sweeps | pass | pass |
| `cargo test -p borzoi-print` | 60 pass | 60 pass |
| `cargo test -p borzoi-sema` | 2,293 pass | not run |
| `sema`'s 8 corpus sweeps | pass | not run |
| `cargo test -p borzoi` | 1,955 pass | not run |

2124b sits on this commit, and its full run will cover the three that I didn't run again.

**The tests fail without the change.** With `crates/cst/src` put back to `main`'s, the new grid, the new valid-code
test, the old bare-member grid and `nested_module_scope` all fail. Without the condition for `type T = member`, the
new grid and `nested_module_scope` fail. Without the one for object expressions, the new grid fails.

## The tests

- `parser_diff_member_without_equals_grid.rs`: the grid from `refs/reviews/claude/member-without-equals-1323a/2`
  (parent `3d471dd8c`), its review's source, and the object expression above.
- `parser_diff_bare_member_grid.rs` gains `a_second_member_with_no_line_of_its_own`, for the valid code. Six cells
  it listed under #647 agree with FCS now, so I removed them from its list of known differences.
- `parser_diff_ast_ranges.rs` had an exclusion that said to retire it once this was fixed. It is retired.

## What I didn't check

- The whole-project gate (`project-corpus-gate.sh`), `borzoi-corpus-diff`, and anything on macOS.
- Signature files, beyond the crate's own tests. The new grid has none.

## For you to know

- **The landing order.** 2124b and 2124c sit on this one. The five filter branches don't need it; `2124e` needs
  `2124g`.
- **How I made the captured set.** In a checkout of `main` at `a6b183f` I patched `fcs_ast_batch` in
  `crates/cst/tests/all/common/mod.rs` to append each `[label, suffix, source]` as a JSON line to the file in
  `$CAPTURE`. I ran `cargo test -p borzoi-cst --test all -- parser_diff langversion nullness accessor print
  child_views`, stopped it part way through `print_roundtrip`, and ran `sort -u`: 205,753 sources.
- **How I made the half-typed set.** I cut three ordinary files at every column of every line, and also put 35
  unfinished lines before each line, at its column and one level deeper.
- **Correction to my earlier reports.** They counted declarations alone, without type members or modules. I'm
  counting again with both for each branch.
- **The checked-in `*.base.txt` files are older than today's `main`.** `rhs_error_grid` has 657 lines that `main`
  no longer needs, and `unfinished_followers` 826. I left them alone.
