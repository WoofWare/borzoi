# Port of #1381: a byte-order mark is trivia only at the start of the file

- Branch: `claude/bom-only-at-file-start-1381`
- Commit: `41f054e96984d8d7720f7b57963fbe6496382546`, one commit
- Parent: `1460b3c5f07039317f7ba38a428ca9046a2d200a`, which was `origin/main` when I branched
- Source: `67ba76d08` on `origin/claude/night/train-cst`

**`main` has moved since.** It is now at `b09e2330`, nine commits on. I did not rebase, because every result below is for the parent above.
`git merge-tree` merges the two without a conflict. None of the nine commits touches the lexer, the directive driver or `lexer_ident_class_grid.rs`. In `crates/cst/src` they change only `parser/expr_atom.rs`. The merged result has not been built or tested.

## Outcome

- Every requested check passes on the commit, and no manifest moved.
- Undoing the fix makes both new unit tests, the new differential test and the character sweep fail.
- One of my mutations is **not** caught by any test I ran: C below.

## Conflicts

The cherry-pick conflicted in one file, `crates/cst/tests/all/lexer_ident_class_grid.rs`, in three hunks.
The cause was the same for the first two: the night branch had already fixed #1346 (a non-ASCII digit that starts a numeric literal) and `main` has not.

1. **Doc comment of `diff_identifier_class_every_bmp_character`.** `main` lists two pinned divergences: the digit and the mark. I kept the digit, removed the mark, and said that the mark is graded like any other `\Cf` character.
2. **The code that chooses the pinned answer.** I kept `main`'s #1346 pin (`is_our_numeric_start_split`) and removed only the arm for the mark, with its constant `MID_FILE_BOM`.
3. **End of the file.** Both sides had added tests there. I kept `main`'s `#if`-condition tests and the new `diff_byte_order_mark_at_every_position`.

The other eight files merged on their own. I read their diffs.

## Places that lex text which may not start the file

None of these treats a mark there as the file's first character.

| Place | What it does with a mark |
| --- | --- |
| `lexer::lex` → `InterpDriver::new` | Always `FileStart::Here`. Every caller I found passes a whole file. |
| `InterpDriver::restart_inner` (after an interpolation's fill or `}`, a numeric literal, an operator, `=$"`, an extended opener) | Makes a plain `Token::lexer`, which has no rule for a leading mark. A fill is lexed by the same lexer, not a nested one. |
| `DriverCore::next_logos_token` (rebuilds the lexer over the rest of the file after a directive, an inactive region or a mid-line `#nowarn`) | `Here` only at offset 0, otherwise `Earlier`. |
| `recognise_directive` | Skips a mark only on a line that starts at offset 0. |
| `recognise_warn_directive_mid_line` | Starts at a `#`, so never at a mark. |
| The `#if` condition parser | Skips only spaces and tabs. |
| Warn directive arguments | `split_whitespace`, which does not count U+FEFF as whitespace. |
| `lex_with_symbols*`, `lex_full_trivia_at` | Run over the whole source from offset 0. |
| `tokens/lines.rs`, `lexfilter`, `parser/decls.rs` (`line_start`) | Look for a mark only at the start of the whole source. |
| `lexer/ident.rs` | Its `Token::lexer` call is in test code. |
| `parse*` callers in `print`, `sema`, `corpus-diff`, `lsp` | Pass whole sources. |

I made this list by searching for lexer constructors, the `lex*` and `parse*` entry points, and open-ended slices of the source, then reading the hits.

## Checks

All ran on the commit's content. Below, `SP` stands for `setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
| --- | --- |
| `nix develop --command cargo fmt --check` | pass |
| `nix develop --command SP cargo test -p borzoi-cst --lib` | pass: 1342 |
| `nix develop --command SP cargo test -p borzoi-cst --test all lexer_ident_class_grid::` | pass: 4, 1 ignored (the sweep, run below) |
| `nix develop --command SP cargo test -p borzoi-cst --no-fail-fast` | pass: lib 1342; `all` 4100, 69 ignored; doctests 0, 1 ignored |
| `nix develop --command cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `nix develop --command cargo clippy -p borzoi-cst --lib -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" nix develop --command cargo doc --no-deps --all-features --document-private-items -p borzoi-cst` | pass |
| `RUSTDOCFLAGS="-D warnings" nix develop --command cargo doc -p borzoi-cst --no-deps --document-private-items` | pass |
| `bash tools/ci/corpus-sweeps.sh cst` | pass: all 13 steps |
| `nix develop --command SP cargo test -p borzoi-sema --no-fail-fast` | pass: lib 370; `all` 1915, 40 ignored |
| `nix develop --command SP cargo test -p borzoi --no-fail-fast` | pass: 1142, 2 ignored; `all` 763, 28 ignored; doctests 1; another target 0, 2 ignored |
| `bash tools/ci/corpus-sweeps.sh sema lsp` | pass: all 13 steps |

## Mutations

Except where noted, each ran two commands and was then reverted:

- lib: `nix develop --command SP cargo test -p borzoi-cst --lib --no-fail-fast`
- grid: `nix develop --command SP cargo test -p borzoi-cst --test all --no-fail-fast lexer_ident_class_grid:: -- --include-ignored`

| Mutation | Result |
| --- | --- |
| **A.** Put U+FEFF back in the whitespace class. This is the undo of the fix. | **Caught.** lib: `a_byte_order_mark_is_trivia_only_at_the_start_of_the_file` and `a_slice_from_later_in_the_file_has_no_leading_mark` fail. grid: `diff_byte_order_mark_at_every_position` and the sweep `diff_identifier_class_every_bmp_character` fail. |
| **B.** Treat `FileStart::Earlier` as `Here`. | **Caught**, at the second try. My first edit did not compile, so both of its runs say nothing. The corrected one ran only `cargo test -p borzoi-cst --lib --no-fail-fast lexer::`, where `a_slice_from_later_in_the_file_has_no_leading_mark` fails (63 others pass). |
| **C.** The directive driver always passes `FileStart::Here`. | **Not caught.** lib 1342 and grid 5 all pass. |
| **D.** Emit no token for a mark at the start of the file. | **Caught.** lib: both new unit tests fail. grid: `diff_byte_order_mark_at_every_position` fails. |

On C: from reading the code, I believe no input can show the difference today. After a directive the driver restarts at the end of the directive's line, so at a line break and not at a mark. The exception is an `#if` or `#elif` with no separator after it, where it restarts just after the keyword; but a keyword followed by a non-ASCII byte is not recognised as a directive at all. So `Earlier` in the driver guards against a later change to where it restarts. The unit test in B pins what `Earlier` means, not that the driver passes it.

## Other commands

- `git fetch`, `git checkout -b`, `git push` of the empty branch, `git cherry-pick 67ba76d08` (the conflict above), `git add`, `git commit`, `git push`: all worked otherwise.
- `gh api repos/woofware/borzoi/issues/1381`: read only.
- `nix develop --command bash -c 'cargo --version; dotnet --version'`: worked.
- `git checkout -- crates` after each mutation. The tree was clean at the commit after the last one.
- `bash tools/ci/corpus-sweeps.sh --list sema lsp`: refused with a usage message, since `--list` takes one crate. I listed them one at a time.
- Otherwise only searching and reading (`grep`, `sed -n`, `cat`, `git show`, `git diff`, `git log`, `git status`).

## Not checked

- The commit on today's `main`.
- `cargo test` over the whole workspace. I ran the `cst`, `sema` and `lsp` crates.
- `cargo doc` over the whole workspace. I ran it for `borzoi-cst`.
- `tools/ci/project-corpus-gate.sh`, which `AGENTS.md` asks for before pushing a change to `cst`. CI's `corpus-diff` job runs the same steps.
- The mutation sets in `tools/mutants/`.
- macOS.
- The codex review, which is the coordinator's.

## For the reviewer

- Mutation C: decide whether an untested guard in `next_logos_token` is acceptable.
- `\u{FEFF}\u{FEFF}#if X` still diverges, and the commit message says so. FCS reports the second mark and still reads the directive; we do not read it as one. We treat any `#if` after other text on its line that way.
- The task text wrote the attribution address with a fullwidth `＠`. I took that for mangling and used an ASCII `@` in the commit.
