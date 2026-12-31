/// Names that the metadata doesn't have as F# does. Each module has one thing, as
/// what isn't known of one may hide all else in it.
module Fixture

// The tests' project is called so, after its file.
[<assembly: System.Runtime.CompilerServices.InternalsVisibleTo("P")>]
do ()

/// Two functions compiled to one name.
module Compiled =
    [<CompiledName("Pair")>]
    let pairOfInt (x: int) = x

    [<CompiledName("Pair")>]
    let pairOfString (x: string) = x

module CompiledPatterns =
    [<CompiledName("Pattern")>]
    let (|OfInt|_|) (x: int) = Some x

    [<CompiledName("Pattern")>]
    let (|OfString|_|) (x: string) = Some x

/// Two of one name whose parameters tell them apart.
module Overloaded =
    [<CompiledName("Pair")>]
    let pairOfOne (x: int) = x

    [<CompiledName("Pair")>]
    let pairOfTwo (x: int) (y: int) = x + y

module Literals =
    [<CompiledName("CompiledLiteral"); Literal>]
    let NamedLiteral = 3

module MoreLiterals =
    [<Literal>]
    let IntLiteral = 3

    [<Literal>]
    let DecimalLiteral = 1.5M

    let notLiteral = 1.5M

/// F# has the pattern of this class among those of the module.
module InClass =
    type Holder() =
        let (|InHolder|_|) (x: int) = if x = 0 then Some x else None

        member _.Holds x =
            match x with
            | InHolder y -> y
            | _ -> 1

module Quoted =
    type ``with space``() = class end
    type ``lazy``() = class end
    type ``fun``<'a>() = class end
    type ``mod``<'a>() = class end

module Internals =
    let internal internalValue = 1
    let private privateValue = 2
    let internal (|InternalPattern|_|) (x: int) = Some x
    let publicValue = 3

module InternalTypes =
    type internal InternalClass() = class end
    type internal InternalUnion = | InternalCase

module InternalOpened =
    [<AutoOpen>]
    module internal Within =
        let inInternalOpened = 1

module internal InternalModule =
    let inInternalModule = 1

    type ClassInInternalModule() = class end

    type RecordInInternalModule = { LabelInInternalModule: int }

    exception ExceptionInInternalModule

    module Within =
        let within = 1

module private PrivateModule =
    let inPrivateModule = 1

/// The class opens its static members.
module SelfOpened =
    [<AutoOpen>]
    type Statics() =
        static member StaticProperty = 1
        static member StaticMethod() = 1

module Kinds =
    exception Failure2 of int
    type Enumeration = | One = 1
    type Handler = delegate of int -> int
    [<Struct>] type StructUnion = | StructCase
    [<Struct>] type StructRecord = { StructLabel: int }
    type Pair = int * int
    type StructPair = (struct (int * int))
    type Function = int -> int
    type Text = string
    type Contract = interface end
    [<Measure>] type unitOfMeasure
    let (|Total1|Total2|) x = if x = 0 then Total1 else Total2
