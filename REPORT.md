# Report for 2081a: named arguments by token

Commit: `b2992ead22549ca3e8c279c2c8a483e98a2feb00` on `claude/named-argument-tokens-2081a`, one commit on `main` at
`3811aca4`. It is the first of the four that replace `claude/undecided-expectation-2081`.

## What was wrong

F# reads `M(x (* c *) = e)` as it reads `M(x = e)`. The resolver and inference each
compared the operator's text, comment included, with `=`. With a comment before it both
read an equality. All of this is on `main`:

| Program | Published | FCS |
|---|---|---|
| `let f startIndex = "s".Remove(startIndex (* c *) = 0)`, valid | `int -> string` | `'a -> string` |
| `T.S(a (* c *) = a)`, valid, with `a` a parameter of `S` and a local | the label is the local | the label is the parameter |

A line break does no harm, since the text was trimmed.

## What changed

- `named_arg_shape` (`resolve/exprs.rs`) compares the operator's one token that is not
  trivia.
- `is_named_arg` (`infer/members.rs`) asks that function. The copy is gone.

`named_arg_shape` also decides the constructor fallback and the names a
`[<CustomOperation>]` supplies, so those are fixed with it, and the test has both.

## The claims I was asked to check

| Claim | |
|---|---|
| A comment before `=` hides a named field | true |
| `"s".Remove(startIndex (*c*) = 0)` is wrong today | true |
| `op_Equality bad x` names a field | true, and `(=) bad x` too |
| `q.Foo("s".Length)` publishes a member FCS does not check | true, on `main` |
| After `let k0 = [ q; mono ]`, `match q with Some 1 -> "s".Length` does | **false**: nothing is published there, nor in 1365 variants (13 ways to fix `q`, 21 patterns, 5 places) |

For the filed one: `T.S(op_Equality a a)` is valid, and the resolver binds the first `a` to
the local, where FCS names the parameter of `S`. Not changed here.

## The test

`named_argument_trivia_diff` takes 31 calls, attributes and equalities, and fills each
token boundary with a comment, a spaced comment, a line break, or a line comment and a
line break: 964 programs. Where FCS's uses, types, binders and error count stay the same
(960 of them), so must every resolution, attribute resolution, type, binder, member and
receiver of ours. Each program as written is also held to FCS for types and binders.
Without the change it fails 69 times.

`resolve_named_args_diff` gains two calls with `+` where `=` would be.

## Mutations

| Mutation | Result |
|---|---|
| The operator compared by its text (`main`) | caught, `trivia_in_a_named_argument_changes_no_answer` |
| Any operator taken for `=` | caught, `named_argument_labels_never_bind_a_local` (the two new calls) |
| No operator taken for `=` | caught, 3 tests |
| Inference reads no argument as named | caught, 2 tests |
| An operator of several tokens taken by its first | not caught: an infix operator is one token |

## Manifests

None moves.

## Commands

On the pushed commit, but where the table says otherwise.

| Command | Result |
|---|---|
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean. It failed once, on a disallowed method in the new test, since fixed |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | clean (1) |
| `cargo doc` with `-D warnings`: `borzoi-sema` with all features and with none, and `borzoi-oracle-harness` | clean (1) |
| `cargo test -p borzoi-sema --lib` | 370 passed (1) |
| `cargo test -p borzoi-oracle-harness` | passed (1) |
| `cargo test -p borzoi-sema --test all`, every group | 1924 passed, 40 ignored (1) |
| the two groups the last edits touched | passed |
| `corpus-sweeps.sh sema`, all 8 steps | passed |
| `cargo test -p borzoi` | 1161 unit and 771 integration tests passed, and the 4 in its other targets |
| `corpus-sweeps.sh lsp` | all 6 steps passed |

(1) On the commit before two last edits to test files, a lint fix and the two calls with
`+`. The product code is the same.

## Not checked

`project-corpus-gate.sh`. No `codex` review was run, as the brief asks.
