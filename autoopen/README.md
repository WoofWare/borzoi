# `[<AutoOpen>]` is read from the wrong place, and `main` gives a wrong answer for it

A fault that `main` has today, found on the way. It doesn't depend on the new design.

**What F# does.** The F# compiler reads an F# library from its signature data. Whether a module opens by itself is an attribute on the signature's entity (`AddModuleOrNamespaceRefsToNameEnv`, `NameResolution.fs:1642`, by way of `EntityHasWellKnownAttribute`).

**What we do.** `borzoi-assembly` takes `Entity::is_auto_open` (and `is_require_qualified_access`) from the custom attributes in the IL. The compiler writes the *implementation's* attributes there. With no `.fsi` the two are the same. With one, they can differ, and F# accepts that without a warning.

**A library and a program** (this folder; .NET SDK 10.0.401):

- `AutoLib.fsi` has a plain `module Hidden` with `shared: string`, and `[<AutoOpen>] module Shown` with `other: string`. `AutoLib.fs` has the attribute on `Hidden` instead.
- `App.fs` declares its own `shared = 1` and `other = 1`, and then writes `open AutoLib`.

It compiles with `let a: int = shared` and `let b: string = other`, so the types prove which is which: `Hidden` stays shut, and `Shown` opens.

| Name | F# | `main` |
|---|---|---|
| `shared` (App.fs:11) | the file's own value | **wrong**: the library's `AutoLib.Hidden.shared` |
| `other` (App.fs:14) | the library's `Shown.other` | declines |

So `main` can give a wrong answer, and not only decline.

**In real code.** `Fantomas.FCS` 7.0.3, which `WoofWare.Expect` references, has two such modules (`Position` and `TaggedText`, a few hundred values). No use in that project is wrong for it, since none of its names is one of those values.

**How to repeat it.** Pack `AutoLib` (`GenerateDocumentationFile` off), reference the package from a project that holds `App.fs`, restore, and run `borzoi-name-env projects App.fsproj` from the spike. A bare `<Reference>` with a `HintPath` won't do: we don't serve those. It prints `[WRONG / right] 1`: `main` wrong, the replay right. With `NAME_ENV_READER=as-is`, the replay reads the attribute as `main` does, and is wrong too.

**The repair.** Take both attributes from the signature wherever the library has one that can be read. `spike_facts` in the spike's `crates/assembly/src/fsharp_pickle_merge.rs` shows that the data is there.
