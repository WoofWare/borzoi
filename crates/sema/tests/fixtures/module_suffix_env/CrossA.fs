namespace Grid

// A plain `X` holding a suffixed `B`: FCS renders `B`'s exception
// `Grid.X.BModule.E`, as it prints `CrossB.fs`'s class.
module X =
    [<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
    module B =
        exception E of int
