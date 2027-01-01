// F# fixture for a row that is its entity's own but not at its F# path
// (`crates/assembly/src/pickle_join.rs`, `JoinVerdict::Displaced`).
//
// The IL writer splits a type name at its last `.`, so `[<CompiledName("Inner.
// Dotted")>]` in namespace `RowIdentityDotted` writes a row named `Dotted` in
// namespace `RowIdentityDotted.Inner` — while F# names the type
// `RowIdentityDotted.Dotted`, and `RowIdentityDotted.Inner` is FS0039. No
// reading of that row may make it look like an F# entity, and an image holding
// one is not one whose pickle describes every row it reaches.

namespace RowIdentityDotted

/// Row `Dotted` in namespace `RowIdentityDotted.Inner`.
[<CompiledName("Inner.Dotted")>]
type Dotted =
    | DA
    | DB

/// Row `Split` in namespace `RowIdentityDotted.Inner`. In the reference assembly, which
/// leaves out the private getter, nothing but the signature says that `Shown` is
/// renamed.
[<CompiledName("Inner.Split")>]
type Split() =
    [<CompiledName("Hidden")>]
    static member val Shown = 1 with private get, set

/// A plain union beside it, which on an authoritative image would get its cases.
type Plain =
    | PA
    | PB

// Two pairs of types of which one has the other's name as its compiled one. F# allows that
// across two blocks of a namespace.

/// Row `Twin`, and it renames a property.
[<CompiledName("Twin")>]
type First() =
    [<CompiledName("Shared")>]
    static member Own = 1

/// Row `Right`.
[<CompiledName("Right")>]
type Left() =
    static member Plain = 1

namespace RowIdentityDotted

/// Row `Other`.
[<CompiledName("Other")>]
type Twin =
    static member Plain = 1

/// Row `More`, and it renames a property. The signature refers to the type as
/// `RowIdentityDotted.Right`, which `Left` is compiled to.
[<CompiledName("More")>]
type Right =
    [<CompiledName("Shared")>]
    static member Own = 1
