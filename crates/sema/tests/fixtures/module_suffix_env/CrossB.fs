namespace Grid

// A suffixed `X`, in a file of its own, holding a plain `BModule`.
[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module X =
    module BModule =
        type E() =
            class
            end
