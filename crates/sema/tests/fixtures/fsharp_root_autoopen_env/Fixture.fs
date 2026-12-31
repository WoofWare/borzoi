namespace Foo.Top.FSharp.Reflection

type FSharpType() =
    static member IsUnion(t: System.Type) = false

namespace Foo.Top

module AssemblyAttributes =
    [<assembly: AutoOpen("Foo.Top")>]
    do ()
