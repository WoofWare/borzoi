# #2481: a library's own module that F# reads first (parked, in progress)

Branch `claude/library-module-in-own-namespace-2481`: one commit, `d891a2b`,
on `origin/main` `cf2f47f`. Pushed as it stands, at the coordinator's
request (quota). **Not finished:** the fresh reviewer's findings below are
not addressed, and the gate ran on the commit before its last two changes.

## What it does

Once an expression's dotted path has its library answer, another library
module called like the head gives no answer instead, if F# reads it at or
ahead of the module we found and it may hold the next name
(`library_module_may_take_head`, `AssemblyEnv::module_may_hold`). In
scope are the modules directly in each path open here and in each
`[<AutoOpen>]` module there. The order is F#'s, newest first: explicit
opens, the block's own namespace, the implicit opens (as one rank), then
the root. As the path's last name, only what an expression reads counts:
a value, case or pattern, or a type that is constructed. A next name that
isn't plain counts as held.

## How I know

- **`library_own_module_grid`** (30 cells, against FCS). The library holds
  `App.List`, `Lib2.Opened.Seq` (the assembly opens `Lib2`) and
  `Lib3.Opened3.Option`. The probes are `List.map`, `Seq.length`,
  `Option.get` and three names only FSharp.Core's modules hold, each in
  five scopes. On main, 7 cells name the wrong module; now they give no
  answer. Every cell where F# takes FSharp.Core's module, or the library's
  through `open App`, is answered.
- **`dotted_head_order_grid`:** the 2 known wrong answers of `HEEa1Im1`
  (`#1778`) now give none.
- **`assembly_container_precedence_grid`** holds the last-name rule. Its
  `S2` and `S6` fallback cells (a submodule or record of the name in a
  newer module) must still answer, and do.
- **Undo checks:**

  | Part undone | Effect |
  |---|---|
  | ranking the enclosing namespace | wrong answers at `List.map` |
  | the `[<AutoOpen>]` children | `Seq.length` wrong |
  | "at or ahead" | the fallback cells lose their answers |
  | the last-name rule | `S2` and `S6` lose their answers |

- **Cost against main** (first gate run): the pinned project corpus keeps
  26,728 answers, `resolve-corpus` 22,894 matches, and inference
  25,404 / 20,275.

## Where it stands

- The full gate ran on the first commit. `sema` had 2 failures there,
  both fixed since:
  - `dotted_head_order_grid`'s manifest, now regenerated;
  - `assembly_container_precedence_grid`'s `S2`/`S6`, the last-name rule.

  After those, only the three affected grids were rerun, and they pass. A
  full gate on `d891a2b` was running when I was asked to stop.
- **The fresh reviewer's findings, not yet addressed:**
  1. **A library's root-level module** (no namespace), or one in a
     root-level `[<AutoOpen>]` module, is newer in F#'s order than
     FSharp.Core's implicit opens. The check ranks the root last, so it
     still commits to FSharp.Core's. Fix: rank the root with the implicit
     opens.
  2. **A head that main answers as a type** (`Math.Max` after
     `open System`, beside a library's `App.Math`). FCS searches modules
     before types at any rank. The check returns early when the head isn't
     a module. This is older than the change but the same issue. Fix:
     decline there if any library module of the name in scope may hold the
     next name.
  3. **Modules reached through an opened module** (`open Lib.M`, whose
     `[<AutoOpen>] module Inner` holds `List`) are invisible to
     `modules_at`, which reads namespaces only. Unconfirmed whether the
     main walk already handles it. It wants a grid cell.
  4. **Cost:** the check runs on nearly every `List.x` and builds vectors
     per contributor, and it walks nested `[<AutoOpen>]` modules twice.
     Fix: return early when only one module in all references has the
     head's name; drop the repeated walk.
- **Type paths** are left alone.
