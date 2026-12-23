# Find-references folds only what it needs

Stack `lsp-references-speed`. Branch: `claude/night/lsp-references-speed`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**This stack starts somewhere else.** It follows a finished stack. Start from the tip of its branch: `git fetch origin claude/night/lsp-references-reason && git switch -c claude/night/lsp-references-speed FETCH_HEAD`. The code has moved on since the tickets were written, so check each one against what that branch changed.

**Why these belong together.** This edits the function the finished stack `lsp-references-reason` rewrote.

## 1. lsp: find-references folds the whole project before it knows its target

Issue: [1524](https://github.com/WoofWare/borzoi/issues/1524). Size M. Value: performance.

**Claim.** A references request folds, and where needed infers, only the Compile prefix up to the cursor's file unless the served target can be used in a later file. The targets that stay narrow are a deferral or Unresolved, nothing served, and a file-scoped Local (one whose `placed_type_index` is None). Every other target widens to the whole project, and the target is read again from the wide fold. Every answer is identical to today's.

**First test.** In crates/lsp/tests/all/handlers_references.rs, modelled on `project_definition_folds_only_the_prefix_up_to_the_cursor_file` in handlers_definition.rs. Use a plain `<Project>` (no Sdk) compiling A.fs `module A\nlet f p = p\n` then B.fs `module B\nlet y = 1\n`. Ask for references at the use of `p` in A.fs with the declaration included. The two locations are right today, but `state.semantic.cached_resolved_len(&proj)` is `Some(2)`; it must be `Some(1)`. No reference tool is involved. Then add a third Compile item to the table in `references_infer_only_where_the_target_may_be_inferences`, so that a deferred qualifier in file 1 of 3 resolves and infers 2 items, not 3.

**Files.** `crates/lsp/src/handlers/references.rs`, `crates/lsp/tests/all/handlers_references.rs`, `crates/lsp/tests/all/references_served_target_exhaustive.rs`

**Suites.** borzoi

**Note.** It was left out of the first stacks for this reason, which may now be out of date: After foundation 1782. Its stage 13 rewrites project_references, the function this ticket narrows. It is ready to write on top of that stage, and gains more once #1476 (in stack lsp-hover-reasons) has landed.

**What the first reader found on 1524.** `project_references` still folds every Compile item before it looks at the cursor, and infers every item when the resolver leaves the cursor undecided. Go-to-definition already finds the same target from the prefix fold. A cached prefix is extended incrementally when a deeper one is asked for, so narrowing first does not lose work for a later wide request. Root cause: crates/lsp/src/handlers/references.rs::project_references passes `usize::MAX` to both fold calls before it computes the served target. collect_locations also computes the label ranges of every file, whether or not the file records the target. The oracle for unchanged answers is `references_serve_the_served_target_at_every_cursor`; it needs System.Runtime.dll from an SDK ref pack (BORZOI_SYSTEM_RUNTIME_DLL or DOTNET_ROOT), not a build. Take the undecided path as: prefix resolve, then prefix inference, then wide inference only if the served target is a Member. Handles must not be compared across folds whose envs may differ: find the cursor's index and target again in the wide fold. Compute label ranges only for a file with a matching range, since the filter only drops matches. 1601 edits the same function, so put both on one branch with 1601 first.
- crates/lsp/src/handlers/references.rs:207 `semantic.resolved_prefix_and_env_watched(&project, usize::MAX, workspace, docs, watch)?`
- crates/lsp/src/handlers/references.rs:232 `semantic.inferred_prefix_watched(&project, usize::MAX, workspace, docs, watch)?`
- crates/lsp/src/handlers/references.rs:406 `ambiguous_argument_label_ranges(parses.files()[file_idx].file.syntax());` run for every scanned file, before asking whether it records the target
- crates/lsp/tests/all/references_served_target_exhaustive.rs:548 asserts `cached_resolved_len(&project)` is `Some(2)` for every cursor kind, a parameter included
- crates/lsp/src/semantic.rs:1753 `A request within the cached prefix is a hit; a deeper one extends it (incrementally, reusing what's there)`
