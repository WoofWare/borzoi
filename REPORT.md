# 2502-withhold, part A: now c4f7baa35, on main 50fa1d72b

## Update: Codex round 2 (five findings) fixed

1. `#if` inside a name: the reading skips trivia by `SyntaxKind::is_trivia()`.
2. Only the file's own header counts (a nested module in a headerless file
   doesn't).
3. **Turned round:** only an answer in a library goes where a friend's
   non-public name may be open. A project answer goes only where an `open`
   after its declaration may bring one in (F# then takes that); an earlier
   file's declaration precedes every `open` here; a parameter or a local
   keeps its answer. The grid found my first try wrong: this file's
   module-level values are `Item`s, which I had taken for earlier files'
   (the project's `N` declared after the `open` lost a right answer); it now
   asks `ResolvedFile::resolved_def` where the file declares it.
4. The pass doesn't run unless a grant may name the project; the `open`s in
   scope are made once per set of them and lent (`Rc`).
5. The grid no longer excuses a union left out of the `.fsi`.

**Grid:** a headerless last file whose nested modules use the names, a
`#if` inside a name, and a project `let`, type and parameter of the name
before and after the `open`. **Undo checks:** 3 bites in the grid ("the
project's own name went"); 1 and 2 by unit tests (both fail without their
fix); in the grid they don't bite, as main gives those uses no answer.

**Checks** on 42082c836: fmt, clippy (workspace, featureless sema and
assembly), strict docs, tests sema, lsp and corpus-diff all pass (this time
`library_names_diff` too). Rebased cleanly onto 50fa1d72b (one parser
commit), then clippy and this change's tests again. PawPrint.Test and
Expect.Test unchanged: 6 and 4 withheld, in-project matches untouched.

---

## Update: Codex round 1 (eight findings) fixed

**No single resolver function takes every use apart**, so I repaired my
reading rather than hook the resolver: dotted paths go through three
`Segments` sites, bare names (the common case, the issue's `C1`) through
the name tables each `open` contributes, case patterns and attributes
through their own. The repair reuses the resolver's `rooting::split_root`
and `extension_names::parenthesised_operator`.

1. `global.`: a path starting with it is read from the root alone (no
   `open`s), and `open global.B` opens `B` (`split_root`).
2. `U.C2`: a union's cases are listed behind the union's name too.
3. One entry per friend library (`Friend { grants, names }`), so an
   unreadable index can't shift the grants.
4. `Ops.(++)` and a bare `a +! b`: operators by their compiled name
   (`op_PlusPlus`), as the index lists them.
5. Every definition in the file keeps its answer, whatever it is.
6. A header's path is kept once, with a length per prefix.
7. `friend_assembly` asserts by itself that F# binds `C1` to `B.Whole.C1`.
8. `AssemblyEnv::forget_friends` (test-support), which
   `BORZOI_HIDE_GRANTS` now uses: no friends at all.

**Grid dimension, how a use is written:** bare, in backticks, paths of two
and three names, from `global.`, a case behind its type (the decoy union
now has the cell's name), an operator (new kind) bare, in parentheses and
behind its module, and a definition of the name in the project.

**Undo checks:** 5 bites in the grid ("a definition's answer went"). 2
doesn't in the grid (main gives `U.N` no answer when two opened unions share
the name), so a unit test holds it and fails without it. 1, 4 and the
backticks are held by a unit test of the reading, each form directly.

**Checks:** fmt, workspace clippy, featureless clippy sema/assembly, strict
docs; tests: lsp, corpus-diff pass; sema all but `library_names_diff` (the
fcs-dump timeout under load), which passes alone with the longer timeout.
PawPrint.Test and Expect.Test: unchanged, 6 and 4 withheld.

---

## Update: rebased onto step 4's final version

- Conflicts in `semantic.rs`, `infer/mod.rs`, `test_support.rs`,
  `library_names_diff.rs`: each kept the base's new code with mine beside.
- **No `Reach`:** the pass builds a `Place` for each use it asks about (the
  `open`s in scope, abbreviations, header, `rec`, a syntax error before it,
  a `namespace global` block with an `open`, an `open type`). Where
  `Reach::at` gives none, the first name is anything a friend library calls
  so, opened or not: only a name some friend has non-public goes, not every
  name at the place. **Cost in PawPrint.Test and Expect.Test: none**, the
  same 6 and 4 as before (measured with and without grants). A unit
  assertion covers the lookup without a reach.
- **The 8 accepted** (your ruling); the commit message names them as the
  price against the wrong answers removed.
- corpus-diff's `friend_assembly` (the issue's program, #2533) asserted that
  we bind `C1` wrongly; it now asserts no answer there, by
  `friend_only_name`.
- Checks: fmt, workspace clippy, featureless clippy sema/assembly, strict
  docs sema (with/without features) and lsp; tests: lsp all pass,
  corpus-diff all pass, sema all but `library_names_diff` (the fcs-dump
  timeout under load; it passed on this rebase run alone with
  `BORZOI_CHILD_TIMEOUT_SECS=900`, as did the grids and
  `assembly_entities_diff`).

---

Branch `claude/withhold-internal-names-2502`, one commit on
`claude/names-in-reach-1981`. Part B (members)
not started, per your stop until 6 January. No break-it subagent was run
(your "no subagents").

## The claim

If a library's `InternalsVisibleTo` may name the project, a use gets no
answer where that library has something non-public that F# could bind along
the use's dotted path. Everything else is as on main: an answer stays or
goes, never changes. Narrowed from your wording in two places, because the
literal one lost 497 right answers in PawPrint.Test (see below):

- at the last name of a path: anything non-public; in a type position
  (`x: T`, `List<T>`, an attribute) only a type;
- before the last name: anything non-public but a module or namespace. F#
  looks the next name up in those, and the index lists all they hold, so an
  internal module matters only if it has the next name, which that name's
  own lookup then finds. A type, a value or a union case still counts there
  (a member may follow it).

Each `open`, and each namespace/module the file declares, counts in the
namespace or module that holds it, regardless of position there. Project
name from the evaluation (graph entry's `output_name`), in the env's cache
key; unknown name or unreadable grant = may name the project.

## What the index gives

As planned: a `public` flag beside each module value and union case
(`Listed`), which `fcs-dump assembly-entities` now also reports, so
`assembly_entities_diff` holds it to FCS over every library it reads.
`LibraryNames` gained access (with the modules/types around), active
pattern cases, and `along` (a dotted path, name by name).

## Measured

| | wrong removed | right lost |
|---|---|---|
| WoofWare.PawPrint.Test | 2 (`UnaryConstIlOp.execute`, both) | 4 |
| WoofWare.Expect.Test | 0 | 4 |
| WoofWare.Incremental.Test | — | 0 (nothing withheld; FCS has 1974 errors there) |
| own_module_contest_grid | 2 cells | 5 (2 cells) |
| friend_names_diff (App) | 3 (exception, value, union case) | 0 |

Before narrowing: PawPrint 497 right lost (`ImmutableArray.Empty`,
`x: ImmutableArray<_>`, `UnaryConstIlOp.Blt`: an internal module beside a
public type of its name).

**The 8 right answers still lost (accepted)** are one shape: a union case with fields,
whose representation isn't public, named like a public module
(`NormalisedManagedPointerSource.value`, `Diff.patience`). F# reads the
module. Not counting union cases before the last name is unsound (the
contest grid has a fieldless case, which is a value, bound by F#), so telling
them apart needs each case's field count in the index. **Your call: accept
the 8, or add the field count (small: one more field in `Listed`, and the
oracle reports it).**

Corpus: not run (quota). The rule only acts where a reference has an
`InternalsVisibleTo`, and `resolve_real_project_diff` asserts "same or none"
for every answer of any project it's run on.

## Tests

- `friend_names_diff` (new, not ignored): 9 kinds × public / internal /
  private / left out of `.fsi`, for `App` and `Other`, held to FCS told the
  name; checks "same or none", nothing lost for `Other`, the wrong ones go
  for `App`, and nothing goes where a module can't be meant (in a type, or
  lacking the name).
- `library_names` unit test of access; `grants` unit tests.
- Undo: with the grants hidden the grid's 3 wrong answers come back.
- Gate: fmt, workspace clippy, featureless clippy cst/assembly/msbuild/sema,
  strict docs (assembly, sema, lsp, oracle-harness, corpus-diff; assembly and
  sema also without features), tests of assembly, oracle-harness,
  corpus-diff, lsp: pass. sema: all but `library_names_diff`, which times
  out at 120s waiting on fcs-dump under load here and passes alone with
  `BORZOI_CHILD_TIMEOUT_SECS=900`.

## Issue text for you to file

**A union case the project can't see still binds.** If a library declares
`type U = internal N | O` (or `private`) and a public `N` of another kind is
opened earlier, F# binds a later `N` to the inaccessible case and reports
"The union cases or fields of the type 'U' are not accessible from this
code location"; we answer the public `N`. Wrong answer in a program that
doesn't compile, for any project. `friend_names_diff` exempts those sites.

## Size

About 520 product lines without tests and comments (grant reader 67,
resolver pass ~225, `LibraryNames` ~115, env ~65, LSP wiring 33, index 22),
past your 350: the resolver pass reads dotted names and scopes from the
tree.
