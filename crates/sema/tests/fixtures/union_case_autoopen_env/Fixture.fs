// Auto-opened into every file that references this assembly, beside
// FSharp.Core's own implicit opens (the attribute is at the end). Which of two
// same-named implicit names a file binds is decided by assembly reference
// order.
namespace Shadow.Implicit

/// `Ok` collides with FSharp.Core's `Result.Ok` across implicit surfaces;
/// `Fresh` collides with nothing.
type Alt =
    | Ok of int
    | Fresh of int

/// Two unions of one namespace declaring one case name: the later wins, by an
/// order the projection reads from metadata rather than from the signature.
type First =
    | Twice of int
    | OnlyFirst

type Second =
    | Twice of string
    | OnlySecond

/// A constructible class takes `Error`'s unqualified constructor slot in
/// every file, ahead of anything the file opens.
type Error(message: string) =
    member _.Message = message

/// Two cases of one name and a value of it. The value is added after every
/// case of the namespace, so it is what the name means, whichever case won
/// before it.
type Left =
    | Both
    | OnlyLeft

type Right =
    | Both
    | OnlyRight

/// A case no consumer may name, which F# puts in scope all the same.
type Concealed =
    private
    | Hidden
    | Reveal

[<AutoOpen>]
module Values =
    let Both = "both"
    let Hidden = "hidden"
    let Late = "late"

/// A case added after the value of its name.
[<AutoOpen>]
module ValuesThenCase =
    type Afterwards =
        | Late
        | OnlyLate

module internal AssemblyAttributes =
    [<assembly: AutoOpen("Shadow.Implicit")>]
    do ()

// Opened by the rows that name it: a hidden case, and below it classes that
// have the names of hidden cases.
namespace Shadow.Conceal

type Veiled = private | Unveil

namespace Shadow.Later

type Reveal() =
    member _.X = 1

type Unveil() =
    member _.X = 1
