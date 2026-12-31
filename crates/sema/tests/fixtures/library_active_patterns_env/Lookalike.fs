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
