// Recognizers a consumer reaches with no source `open`, through the
// assembly-level `[<assembly: AutoOpen>]` attributes at the end.

// A namespace the manifest opens: its `[<AutoOpen>]` module's recognizers
// are in pattern scope in every file.
namespace Demo.ApImplicit

// Union cases on the namespace's own surface, which FCS folds before its
// `[<AutoOpen>]` modules: a tag of the same name below holds the name in the
// pattern table, so `UnionDivBy x` and `CrossDivBy x` apply the recognizer.
type Shape =
    | UnionDivBy of int
    | CrossDivBy of int

[<AutoOpen>]
module Recognizers =
    // Partial single-case with one parameter: `ImplicitDivBy divisor` makes
    // `divisor` a parameter, an outer value.
    let (|ImplicitDivBy|_|) (d: int) (n: int) = if n % d = 0 then Some () else None

    // The same tag as one in `DirectRecognizers` below: which of the two FCS
    // applies last is the attributes' order, which the consumer does not model.
    let (|ContestedDivBy|_|) (d: int) (n: int) = if n % d = 0 then Some () else None

    // A tag, then a literal of its name: the literal is the later entry in
    // FCS's pattern table, a constant pattern, so `LitShadow x` is an error.
    let (|LitShadow|_|) (d: int) (n: int) = if n % d = 0 then Some () else None

    [<Literal>]
    let LitShadow = 7

    // A tag, then an exception of its name in an `[<AutoOpen>]` child, which
    // FCS folds after the parent's values: `CaseShadow x` is the exception,
    // and `x` binds.
    let (|CaseShadow|_|) (d: int) (n: int) = if n % d = 0 then Some () else None

    // A tag named like a union case of the namespace above.
    let (|UnionDivBy|_|) (d: int) (n: int) = if n % d = 0 then Some () else None

    [<AutoOpen>]
    module Inner =
        exception CaseShadow of int

// A module the manifest names directly.
namespace Demo.ApDirect

module DirectRecognizers =
    let (|DirectDivBy|_|) (d: int) (n: int) = if n % d = 0 then Some () else None

    let (|ContestedDivBy|_|) (d: int) (n: int) = if n % d = 0 then Some () else None

    // A tag named like a union case of `Demo.ApImplicit`, another implicit
    // surface.
    let (|CrossDivBy|_|) (d: int) (n: int) = if n % d = 0 then Some () else None

namespace Demo.ApManifest

[<assembly: AutoOpen("Demo.ApImplicit")>]
[<assembly: AutoOpen("Demo.ApDirect.DirectRecognizers")>]
do ()
