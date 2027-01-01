Two ways that an earlier name keeps its answer after an `open` has hidden it

**A private module that opens itself.** In another file of namespace `N`, `size` is the private one. We say `Values.size`:

```fsharp
module Values                                  // Values.fs
let size = 2
```
```fsharp
namespace N                                    // Lib.fs
[<AutoOpen>]
module private Helpers =
    let size = 1
```
```fsharp
namespace N                                    // App.fs
open Values
open N
module App =
    let a = size
```

`let id = 1` in `Helpers`, and just `module N.App` in App.fs, makes us say FSharp.Core's `id`.

**A module abbreviation beside a type of the module's name.** `Real` is `Dd.T.Real`, and we say `App.E.Real`. The type `Dd` makes
us miss what `open Ab` brings in. A value does the same:

```fsharp
module Dd                                      // Dd.fs
type T = Real of int
```
```fsharp
module App                                     // App.fs
type Dd = Own of int
type E = Real of int
module In =
    module Ab = Dd
    open Ab
    let a = Real 1
```

**Done when** each gets F#'s answer, or none.
