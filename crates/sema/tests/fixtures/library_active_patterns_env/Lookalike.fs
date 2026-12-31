/// A type of the library's own with the full name of the one that F# functions
/// compile to.
namespace Microsoft.FSharp.Core

type FSharpFunc<'a, 'b> = { First: 'a; Second: 'b }

namespace Pats

module Lookalike =
    /// Takes no parameter: what it gives back isn't a function.
    let (|Look|) (n: int) : Microsoft.FSharp.Core.FSharpFunc<int, int> = { First = n; Second = n }

    /// Takes one.
    let (|LookFrom|) (p: int) (n: int) : Microsoft.FSharp.Core.FSharpFunc<int, int> = { First = p; Second = n }

/// Functions that share a compiled name and don't take as many arguments.
module Shared =
    [<CompiledName("Shared")>]
    let one (x: int) = x

    [<CompiledName("Shared")>]
    let two (x: string) : int -> int = id (fun n -> n + x.Length)

/// Two functions that have the compiled name of an active pattern and aren't
/// one. By its type, the one that isn't hidden would take one parameter and
/// give no result. The other has the same types in it.
module NotAPattern =
    [<CompiledName("|Test|_|")>]
    let internal hidden (x: int) : string -> bool = id (fun s -> x < s.Length)

    [<CompiledName("|Test|_|")>]
    let seen (x: string) : int -> bool = id (fun n -> n > x.Length)
