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
