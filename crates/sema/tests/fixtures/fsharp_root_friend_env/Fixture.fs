namespace FSharp.Reflection

type internal FSharpType() =
    static member IsUnion(t: System.Type) = true

namespace Friend

module AssemblyAttributes =
    [<assembly: System.Runtime.CompilerServices.InternalsVisibleTo("Probe")>]
    do ()

namespace FSharp

/// Compiled as `FSharp.LinqModule`, which F# reads as `FSharp.Linq`.
[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module internal Linq =
    type QueryBuilder() =
        member _.FromFriend = 1
