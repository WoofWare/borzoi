namespace Grid

// `Dup` is compiled `DupModule`, which is `DupModule`'s F# name, so FCS
// renders `Dup`'s exception as it renders `DupModule`'s class.
[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module Dup =
    exception E of int
    let v = 1

[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module DupModule =
    type E() =
        class
        end

    exception X of int
