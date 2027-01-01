# #2208: the whole-list check, after Codex round 2

**Commit:** `a0069b192` on `claude/whole-lists-by-fsharp-equality-2208`, one commit on `origin/main` (`8be0529e9`). It answers Codex round 2, which reviewed the change as `cd8bd45f7` (my `da2fc6bd8`). Earlier reports are in this branch's history.

## What changed

**No walk through abbreviations.**
- **The shortcut by name:** a use is compared with the declarations reached by its own names, and, for a constructor, by its type's name.
- **The slow path:** a use whose symbol is a constructor or an abbreviation (`mayEqualAnotherName`) is compared with every numbered type and constructor.
- **Why every constructor takes the slow path:** a call through an abbreviation equals the abbreviation's declaration, and a constructor's symbol doesn't say which abbreviation it was called through. So I couldn't limit the slow path to constructors reached through an abbreviation. In the earlier fixture, `B 2` (with `type B = A`, `type A = T`) is a constructor of `T`, yet F# counts it as equal to `B`.
- **Both findings go away:** `lookupNames` no longer follows abbreviations, so there is no cycle to mistake and no type argument to lose.

**Finding 3.** The test now also fails on an error in the top-level `Diagnostics`.

**A generated search, `the_numbering_agrees_on_generated_projects`.**
- **The input:** 300 namespaces, in 30 one-file projects, from a seeded generator. Each namespace has three modules, each declaring up to four of:
  - classes and generic classes;
  - abbreviations of a type of its own module or an earlier one (by a path);
  - abbreviations of a generic type's instance, generic abbreviations, and abbreviations through `type Id<'a> = 'a`.
- **Repeated names:** the names are drawn from `A`, `B`, `C` and `G`, so they repeat across modules and namespaces. That gives shapes like `M1.A = M0.A` and `A = Id<C>`.
- **The uses:** each module ends with a constructor call and an annotation for every type visible there.
- **The check:** every use's `Numbers` must equal `Pairwise`, and F# must accept every project.
- **The file's hostile-inputs row** is in `boundaries.tsv`.

**Results.**
- **Both tests pass.**
- **The slow path is load-bearing:** with it turned off, the fixed test fails and the generated one disagrees at 1,565 uses.
- **The corpus doesn't move:** regenerated, the manifest is unchanged, and the outcomes are still 1,602 / 1,309 same / 272 differ / 21 not compared.

## Time

- **What I measured:** WoofWare.PawPrint.Domain, the largest project with no project reference: 34 files, 19,633 uses, 5,879 of them numbered.
  - `uses-project`, whose numbering takes the slow path for constructors, took 10.6 s and 8.4 s over two runs.
  - `symbol-numbers-check`, which does that plus the full pairwise comparison of every use with every numbered declaration, took 7.2 s and 8.5 s.
- **What that means:** the type check dominates, and neither the slow path nor the whole pairwise comparison shows up over its noise.
- **Agreement there:** both numberings agreed on every use. F# reported 20 errors, because the project's NuGet package wasn't referenced in this standalone run, so those uses were numbered as F# read them without it.

**What dropping the shortcut would cost.** If round 3 finds another hole, taking the slow way on the corpus should cost about what today's gate costs, within noise per project. That's from one project, not the corpus: I haven't timed the whole corpus that way.

## The 100 "other" lists: it's the signature case

**What I guessed, and why it was wrong.** I had guessed the cause was a record covering the whole path. Before building on that, I checked which files the 101 symbols whose lists miss an "other" place are declared in. Every one is declared in a file that has a signature file:
- `Scope.fs` has `Scope.fsi`;
- `Cutoff.fs` has `Cutoff.fsi`;
- `Bind.fs` has `Bind.fsi`.

**The handler on the smallest project that shows it.** The project is `Q.fsi` (`val height : int -> int`), `Q.fs` (`let height (x: int) = x + 1`) and `U.fs` (`let h = Q.height 3`).

| Where find-references starts | With `Q.fsi` | Without it |
|---|---|---|
| At `height` in `Q.fs`, without the declaration | **`[]`**, an empty list | `U.fs` 1:8–16, the use |
| At the use in `U.fs`, with the declaration | the use and a declaration | the use and `Q.fs`'s declaration |

**So the cause is the signature link, not the whole path.** A use resolves through the signature, and the search from the implementation's declaration doesn't reach it. That is #2208's own case, not a new issue, so I haven't filed one.

**The answer isn't only short, it's empty.** With every use in a later file, an empty list claims "no uses". #1474 guards this: it gives an empty list only in a file with no signature, but that isn't on main yet.

**The fix.** It is 2208a, which gives no list for a target that a later file may name through a signature file. It is on `claude/references-through-signature-2208a` (`3d4ce2db0`), written against an earlier main, and was parked for quota.
- **What its rule would change:** a refusal for these symbols, not a list.
- **What it would gain:** the 100 lists that miss only "other" places, and the 20 that miss only signature-file uses, would become refusals. That is 120 of the 272. The lists that miss places for several reasons would too, where a signature is among the reasons.
- **The size of the work:** a rebase of an existing commit, plus its tests.
- **Not started:** I haven't started it, as it wasn't in the agreed order. Say if you want it next.

## Checks

All of these ran on `a0069b192`.

| Check | Result |
|---|---|
| `cargo fmt --check` | pass |
| Workspace clippy, `-D warnings`, all targets, all features | pass |
| `cargo doc -p borzoi-corpus-diff`, `-D warnings`, private items | pass |
| Lint job | pass |
| `borzoi-corpus-diff` tests, ignored included | 111 + 78 + 6 pass, both numbering tests among them |
| Corpus gate, regenerated | 0 divergences; the manifest is unchanged |

After the push, main gained #2531, a cst change. I didn't rebase onto it. I didn't run codex.
