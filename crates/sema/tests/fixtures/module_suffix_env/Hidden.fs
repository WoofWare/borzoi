namespace Lib

// The extension member is compiled as `String.Foo`, the exported function's
// quoted name, at the same IL parameter count; the signature hides it.
[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module Hidden =
    let ``String.Foo`` (a: int) (b: int) = a + b

    type System.String with
        member x.Foo(n: int) = n
