# #1254: the plan for answering under every symbol set

The plan is `docs/symbol-sets-plan.md` on `claude/symbol-sets-plan-1254` (`a5e44b3`, on `origin/main` `39acbb9`). One commit, a document only.

## What it says

- **The worlds live in one server, as several folds of the project, one per world.** The evaluation, the assembly env, the texts and the parse memo are shared. The parses, the folds and the refusal record are per world. That's where the prototype's 290 MB a world goes away: it built a whole server per world.
- **Seven steps, each merging alone.** The first two change no answer:
  1. key the folds by project and symbols (one variant per project today);
  2. share parses between symbol sets that agree on what each file read (the branch `claude/parse-cache-by-symbols-read-1254`);
  3. find the worlds (the closure), tested by generated projects, serving nothing yet;
  4. definition and hover over the worlds;
  5. references, symbols, semantic tokens and completion, by the table;
  6. diagnostics;
  7. projects whose `DefineConstants` is unknown.
- **The request table** is the one from report `1254`, point 2.
- **After an edit:** each world refolds incrementally. The worlds are found again only when a changed file's read names change.
- **The limit:** 32 worlds. Past it the project is refused as today, naming the names.
- **Cache keys that need the symbols:** `project_parses`, `resolved_projects`, `prev_resolved`, `inferred_projects`, `observed_fold_refusals`, and the diagnostics `resultId`. Not the env, the evaluation, the `Vfs` or the parse memo.
- **The tests:** the whole-project gate hands FCS the real build's defines (read from MSBuild, as the prototype does) for every project served over worlds. A second check needs no FCS: a server told the real symbols answers every position the worlds answer, the same way. That's the prototype's "right in every world, wrong with the real symbols", held at 0, and it runs on generated projects in the ordinary suite.
- **Left out:** impossible worlds (no name was lost to them), `[<Conditional>]` (filed), and names the SDK can't write (`1254-names`).

## Where I'm unsure

- **That the env is most of the 290 MB.** On my fixtures each world read the referenced assemblies again, but I didn't measure the split. Step 1 plus a count of envs built would show it.
- **Folding each world from the first world's fold** relies on `resolve_project_files_incremental`'s reuse across a different set of parses. It reuses files before the first changed one by design; that it does so between worlds, rather than between edits, is untested.

## Checks

None beyond reading: it's a document. No code changed.
