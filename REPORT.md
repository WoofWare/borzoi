# A library's auto-opened module is lost, and we answer with FSharp.Core's name

Found by the reviewer of #2480. Each case below was built and run with SDK 10.0.401 and compared with the server. It's older than #2480 and separate from it: the order of the DLLs makes no difference. I found no open issue for it, and haven't fixed it, because it's name lookup.

In every case `App` is this, with a `<ProjectReference>` to each library named:

```fsharp
module Main

let used : string = id 1
printfn "%s" used
```

| `App` references | The program prints | We say `id` is |
|---|---|---|
| `Opens` | `Opens` | `Opens`'s (right) |
| `Opens` and `Other` | `Opens` | **FSharp.Core's** |
| `OnModule` | `OnModule` | **FSharp.Core's** |
| `TopLevel` | `TopLevel` | **FSharp.Core's** |

Nothing is marked incomplete in any of them.

```fsharp
// Opens
namespace Company

[<AutoOpen>]
module Prelude =
    let id (x: int) = "Opens"

[<assembly: AutoOpen("Company")>]
do ()

// Other: it only adds something unrelated to the same namespace
namespace Company

module Unrelated =
    let x = 1

// OnModule: the attribute names the module, not its namespace
namespace Company2

module Prelude =
    let id (x: int) = "OnModule"

[<assembly: AutoOpen("Company2.Prelude")>]
do ()

// TopLevel: no attribute on the assembly
[<AutoOpen>]
module Prelude3

let id (x: int) = "TopLevel"
```

The second case is the most ordinary: two libraries of one company, in one namespace.

## Where it comes from

`record_assembly_auto_opens` in `crates/sema/src/assembly_env.rs` drops the opens that it can't model: one whose namespace another assembly also declares (`contested_auto_opens`), and one that names a module (`auto_open_module_handles`). The extension-method gate reads those two lists. As far as these results show, the lookup of a plain name doesn't: it goes on to the next library, or to FSharp.Core, where it should give no answer. I haven't looked at why the third case (`TopLevel`) is lost.

The smallest fix would be to give no answer for a plain name that a dropped open could supply. That costs answers only where such a library is referenced.

## Two rarer ones, which I haven't reduced or checked myself

- **A friend's internals.** If a library has `[<AutoOpen>] module internal …` and `InternalsVisibleTo("App")`, F# uses its names and we don't.
- **`--checked+` in `OtherFlags`.** F# opens FSharp.Core's `Checked` after every library, so `int "3"` is FSharp.Core's again even if a library has its own `int`.
