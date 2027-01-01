# Update: Codex round 4 (P2) fixed, now 6090c9fa3 on main 9536cf3ad

A declaration FCS names no assembly for is no longer taken for another
library's: if its file is one of the project's, the parse panics, naming the
symbol and the file it is used in; otherwise it is outside the project as
before. New test `a_declaration_of_no_assembly_in_a_project_file_is_refused`
(fails without the refusal). WoofWare.PawPrint.Test has no such case: it is
unchanged (2 divergences, #2502's). Checks: fmt, clippy, the six parser
groups (14 pass).

---

# Update: Codex round 3 (P2) fixed, now 683dfbedb on main 9536cf3ad

The question we mean is asked first: a declaration that FCS says another
assembly holds is never one of the project's files, whatever its path
(`parse_fcs_uses_project_of`, given the assembly name FCS was told; the
other five callers pass none, as before). Only then is the file compared,
by the path the project writes.

The canonical fallback stays, now reached only for the project's own
declarations and for FCS's file entries: FCS reports the paths it was given,
so it is there for a path some layer rewrote (a link, a firmlink), and a
path that is canonically two project files is still refused, naming both.

New test `a_file_a_library_shares_is_the_library_s` (fails without the
assembly check). Checks: fmt, clippy, the six parser groups (13 pass),
PawPrint.Test unchanged (2 divergences, #2502's).

---

# Update: Codex round 2 (P2) fixed, now d9f3a3381 on main 0bd00bcdc

`parse_fcs_uses_project` looks a file up by the path the project writes
first, and by its canonical path only if exactly one project file has that;
a path that is canonically two project files panics, naming both. So two
Compile entries that link one file (`A.fsi` linked to `A.fs`) stay two.

New tests: `files_linked_to_one_file_are_told_apart` (fails without the
written-path lookup) and `a_path_that_is_two_project_files_is_refused`.
Checks: fmt, clippy (`-p borzoi --all-targets --all-features`), the six
groups that use the parser (12 pass), and WoofWare.PawPrint.Test unchanged
(2 divergences, both #2502's).

---

# Update: Codex round 1 (P1) fixed, now 158ec69ac on main 71dcd6d9b

The two places that still went by file name now use the full path that
`parse_fcs_uses_project` gives each project file: a file's uses and errors
are FCS's entry for that path (`fcs_file`), and a binder is FCS's
declaration only in the same file by full path (`is_the_declaration`). The
report lines print full paths too. A search of the file for `file_name()`,
`file_stem()` and other bare-name comparisons of paths leaves none (the one
`ends_with` left compares entity name paths).

New test `files_of_one_name_are_told_apart`: `A/Shared.fs` and
`B/Shared.fs`, an error in B only. With the name-only comparisons put back
it fails ("B's error is B's").

Checks: fmt, `cargo clippy -p borzoi --all-targets --all-features -D
warnings`, `cargo test -p borzoi` (all pass), and WoofWare.PawPrint.Test:
still exactly the 2 `UnaryConstIlOp` divergences of #2502.

---

# Update: rebased onto main f40bd010c as c0f8dc324

The branch conflicted with #2533 (which told FCS the assembly name, beside the
duplicate-basename refusal this change removes). Resolved by keeping #2533's
block and dropping the refusal. fmt, `cargo clippy -p borzoi --all-targets
--all-features -D warnings` and the harness's unit tests pass.

WoofWare.PawPrint.Test now gives **2 divergences, both `UnaryConstIlOp`**
(`TestUnaryConstIlOp.fs`): FCS, told the assembly name since #2533, binds
PawPrint's internal module; we bind WoofWare.PawPrint.Domain's public type.
These are #2502's two wrong answers, which part 2 removes, not basename
mix-ups (268 before this change).

---

# pawprint-268: the harness fix

**Commit:** `29e3ff32c` on `claude/files-by-full-path`, one commit on `origin/main`.

## What it claims

`parse_fcs_uses_project`, the reader of FCS's records behind the hand-run `resolve_real_project_diff`, matches FCS's declaration files to the project's by **full path**, each side canonicalised, as `borzoi-corpus-diff` does.
- A declaration in a referenced library's file of the same name is outside the project.
- A project file reached through a link is the same file.
- The test's refusal of projects with two Compile files of one name is gone, because it existed only for the old matching.

## How I know

- **A new unit test** gives a use three declarations: one in the project's `App/Assembly.fs`, the same file through a symlinked folder, and one in `Lib/Assembly.fs`. It expects the first two in the file at the right bytes, and the third outside the project. With the old matching by name it fails.
- **`WoofWare.PawPrint.Test`**, run with this fix on `main`, which gives FCS no assembly name:
  - divergences **268 → 0**;
  - assembly matches 30,600 → 30,771 (+171: the misfiled records now match);
  - 124 oracle errors, as before on `main`: without the name, FCS rejects the files that use the library's internals. The `2502-oracle` branch supplies the name.
- **`WoofWare.Expect.Test`**: 0 divergences, as before.

So the 268 were the harness's, and none was a wrong answer of ours.

## Checks

All pass:
- `cargo fmt --check`;
- workspace clippy `-D warnings`;
- `cargo test -p borzoi`: 1,266 and 830;
- the undo check.

Only test code changed, so I didn't run rustdoc.

**Left to CI:** the rest.
