# 2124a: a member with no block of its own (#2137), second version

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for another review.** Branch `claude/member-without-block-2124a`, one commit, `25e79cafd`, on `main` at
`8b90ee66`. All three regressions are fixed, and nothing in my sets is worse than on `main`.

## The three finds had one cause

After a type that ends with no separator before the next line, `main`'s declaration loop ends the module. That is
the line right of the module's edge and left of the members:

```fsharp
module A = begin
    type T() =
        member _.M = 1; member _.N = 2
 let y = 1
end
```

`main` never meets it, because `T` runs on over what follows. My change gave `T` its end back, and so handed the
loop what it can't take. **So yes, find 1 needs the declaration loop, and I limited the change instead of moving
it.** It now acts only where a separator, or the end of the enclosing body, follows the type's close. Everywhere
else we read what `main` reads. That one condition replaces the two I had before.

1. **P1, valid code.** Accepted, as on `main`. `y` is still in `T`, as on `main`: that is `module-decls`' to fix. A
   test holds the file accepted, and fails once the tree is right too, so that it gets moved.
2. **P1, `type T with`.** The loop is gone. Dropping it loses nothing that `main` keeps.
3. **P2, a `type` after the break.** Covered by the condition.

**It cost little.** Against my first version, 2 declarations in the half-typed files and 50 members in the pairs of
class members stay lost, as on `main`. The 48 misplaced ones you decided to keep no longer arise: `after` stays lost
there and `z` stays in place.

## The random search

It takes 60,561 sources that F# accepts (the suite, the corpus, class members, three ordinary files) and makes one to
three edits, of the kinds you listed; or it builds a file from random declaration, member and expression lines at
nearby columns. It runs both parsers over every case, and asks FCS only where the two differ, so it gets through
about half a million cases a minute. Each find is shrunk by dropping lines and tokens.

- **On `abea0c586` it finds the family of all three in 82 seconds**, and more: valid files rejected where two
  members on one line follow an indented first line, and files wrongly accepted after `type T with member _.P = 1
  member _.Q = 2`.
- **On this commit, 62 minutes and 28 million cases** give 192,564 that the two parsers read differently: better in
  76,760, worse in 2,913.

**What the 2,913 have in common: two breaks, not one.** The first is the member. The second comes later, and is one
that `main` doesn't recover from either, but never met because `T` ran on over it:

```fsharp
type T() = member
type = A
   let
```

I checked that mechanically, on the 2,905 left without repeats. In 2,852 of them `main` has the same fault once the lines before are cut away, or once
the member is made whole. The other 53 are the same thing in shapes the check doesn't see. The commonest are a member
with a stray string before a `let` with a number for a name (`type T() = override _""⏎let 0`), and a broken file with
a stray `namespace` in the middle of a line. None is a valid file.

So the search doesn't keep finding new shapes. It finds this one, at one case in ten thousand.

## Against `main`

FCS decides every source. "Worse" counts each declaration or member that `main` has as FCS does and we have lost or
put in another module.

| set | verdicts and trees | worse | better |
|---|---|---|---|
| half-typed files (8,897) | no change | **0** | 130 |
| every source our `cst` tests send to FCS (205,753) | 12 wrong trees now right | **0** | 256 |
| pairs of class members (27,000) | 270 wrong trees now right | **0** | 6 |
| ways to end a class body's line (8,211) | 118 wrong trees now right | **0** | 6 |
| corpus (6,761 files) | 1 file wrongly rejected, now right | **0** | 6 |
| the new grid (1,896 lines lost on `main`) | no change | **1** | 381, and 12 members |
| 12,000 random sources, seeded, in the repo | 228 verdicts and trees now right | **1** | the rest of 1,024 lines |

**The two that are worse,** each listed in its test with its reason:

- The earlier review's `let z = 3` after `module B = begin … end`, as before.
- One random file that we now wrongly accept. It has a `let` one column too far right, which the filter doesn't
  report (#2118). `main` rejects the file only because it misreads two valid members before that, and accepts it with
  one of them gone.

## The tests

- **The seeded search** is `recovery_sweep::random_edits`: 12,000 sources in 40 seconds, in the existing `recovery`
  step. It fails on `abea0c586`. Its base file comes from `main`, through `tools/cst-grid-base.sh`.
- **The grid** gains a `begin … end` module, a `type` as the line after, and the review's sources 2 and 3 as they
  are. It also says so now where a tree has something the comparison doesn't model, instead of counting no members.
- **The valid code**, as before, with the review's source 1 and an indented first line.

## Moved manifest lines

Unchanged from my first report. No line of a checked-in manifest got worse.

| manifest | line | label |
|---|---|---|
| `parser_corpus`, `parser_corpus_diff` | `TestTP/ProvidedTypes.fs` leaves the list of files we reject | now equal to FCS |
| `parser_corpus_diff` | `Expression/Object - Class 08`, `09`; `Member/Member 12`, `13` | now equal to FCS |
| `parser_corpus_diff` | `Expression/Object - Class 06`, `07`: 1 of 3 declarations compared, now 2 | an improvement |
| `recovery_sweep` | `InRefParam_ExplicitInAttribute.fs@148` | now equal to FCS |
| `nested_module_scope` | 256 lines gone, none added | now equal to FCS |
| `print_roundtrip_corpus`, `infer_corpus_dump`, `silent_region_sweep`, `attr_resolution_corpus` | `ProvidedTypes.fs` only: it parses now, so these grade it for the first time | an improvement |

## Checks

On this commit's product and tests (`tools/cst-grid-base.sh` changed by one word after they started; no check runs
it):

| check | result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | pass |
| `cargo doc`, both ways, `-D warnings`, for `borzoi-cst` and `borzoi-oracle-harness` | pass |
| `cargo test -p borzoi-cst --lib` | 1,351 pass |
| `cargo test -p borzoi-cst --test all` | 4,176 pass |
| `cargo test -p borzoi-oracle-harness` | 285 pass |
| `cst`'s 13 corpus sweeps | pass |
| `cargo test -p borzoi-print` | 60 pass |
| `cargo test -p borzoi-sema`, its 8 sweeps, `cargo test -p borzoi` | running now; I will add the result here. All passed on my first version |

**The tests fail without the change.** Each of these I put back after:

| the parser | what fails |
|---|---|
| `main`'s | the grid, the valid code, the old bare-member grid, `nested_module_scope`, the seeded search |
| `abea0c586`'s | the grid (3 lines), the review's valid file, the seeded search (8 lines) |
| this one without its condition | the grid (91 lines), the review's valid file, `nested_module_scope`, the seeded search (8 lines) |

## What I didn't check

- The whole-project gate (`project-corpus-gate.sh`), `borzoi-corpus-diff`, and anything on macOS.
- Signature files, beyond the crate's own tests. Neither the grid nor the search has any.

## For you to know

- **How I made the captured set** (the 205,753). In a checkout of `main` I patched `fcs_ast_batch` in
  `crates/cst/tests/all/common/mod.rs` to append each `[label, suffix, source]` as a JSON line to the file in
  `$CAPTURE`. I ran `cargo test -p borzoi-cst --test all -- parser_diff langversion nullness accessor print
  child_views`, stopped it part way through `print_roundtrip`, and ran `sort -u`.
- **The checked-in `*.base.txt` files are older than today's `main`.** `rhs_error_grid` has 657 lines that `main`
  no longer needs, and `unfinished_followers` 826. I left them alone.
