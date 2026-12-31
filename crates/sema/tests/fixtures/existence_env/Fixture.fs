// An attribute whose compiled name, not its logical name, is
// `Microsoft.FSharp.Core.AutoOpenAttribute`: FCS reads an attribute by its
// logical identity, so `ByCompiledNameOnly` is no auto-open module.
namespace Microsoft.FSharp.Core

[<CompiledName("AutoOpenAttribute")>]
type OtherAttribute() =
    inherit System.Attribute()

namespace Existence.Markers

[<Microsoft.FSharp.Core.Other>]
module ByCompiledNameOnly =
    let b = 0

[<AutoOpen>]
module ReallyAutoOpen =
    let r = 0

namespace Existence.Targets

open System.Runtime.CompilerServices

type Receiver() =
    member _.Plain = 0

type Methods =
    [<Extension>]
    static member Ext(r: Receiver, i: int) = 0L

module Extensions =
    type Receiver with
        member r.Opt(i: int) = 0L

    type Holder = { H: int }

// Only internal abbreviations live in this namespace.
namespace Existence.AliasOnly

[<System.Runtime.CompilerServices.Extension>]
type internal HiddenAlias = Existence.Targets.Methods

[<AutoOpen>]
type internal HiddenAutoAlias = Existence.Targets.Extensions.Holder

namespace Existence.Kinds

type PublicType() = class end
type internal InternalType() = class end
type private PrivateType() = class end

type PublicAbbrev = int
type internal InternalAbbrev = string
type private PrivateAbbrev = float

exception PublicExn of string
exception internal InternalExn of int
exception internal InternalExnAbbrev = PublicExn

[<Measure>]
type m

[<Measure>]
type internal hidden

[<Measure>]
type internal mAbbrev = m

type Generic<'T> = { Value: 'T }

type internal Union =
    | A
    | B of int

module Public =
    let v = 1
    type Nested = { X: int }

    module internal Inner =
        type private Deep() = class end

[<AutoOpen>]
module internal Auto =
    module Lent =
        let w = 2

[<RequireQualifiedAccess>]
module private Private =
    let p = 3

module Suffixed =
    let s = 4

type Suffixed = { S: int }

// Each kind of value, member, field and union case, public and hidden.
namespace Existence.Names

module Values =
    let plain = 1
    let internal hidden = 2
    let private (++) (a: int) (b: int) = a + b
    let (|Even|Odd|) n = if n % 2 = 0 then Even else Odd
    let ``two words`` = 3

    // F# takes a name with an `@` for one of its own, and doesn't look it up.
    #nowarn 1104
    let ``of@fsharp`` = 3

    let first, second = 4, 5

    [<Literal>]
    let Constant = 6

    [<CompiledName("Renamed")>]
    let original = 7

    // An extension member isn't found in the module that declares it.
    type System.String with
        member s.Extended = s.Length

type internal Shared =
    abstract Get: int
    abstract ToString: unit -> string

type Class(argument: int) =
    static let mutable count = 0

    // Compiled as a method, which F# finds nowhere outside the type.
    let bound (x: int) = x + argument + count

    let event = Event<int>()

    [<DefaultValue>]
    val mutable Field: int

    [<DefaultValue>]
    val mutable internal HiddenField: int

    member _.Get = bound 1

    member _.GetSet
        with get () = argument
        and private set (_: int) = ()

    member _.SetOnly
        with set (_: int) = ()

    member _.Item
        with get (i: int) = i

    member _.Overloaded(x: int) = x
    member private _.Overloaded(x: string) = x
    member internal _.Hidden() = ()
    static member Create() = new Class(1)

    [<CompiledName("Renamed")>]
    member _.Original = 1

    [<CLIEvent>]
    member _.Event = event.Publish

    override _.ToString() = ""

    interface System.IDisposable with
        member _.Dispose() = ()

    // Hidden members with the names of public ones. F# finds them only in `Shared`.
    interface Shared with
        member _.Get = 2
        member _.ToString() = ""

// F# lets a member that is added later have the name of a `let`.
type Extended(argument: int) =
    let shared (x: int) = x + argument
    member _.Uses = shared 1

type Extended with

    member internal _.shared(x: string) = x

type Record =
    { Shown: int
      mutable Changed: int }

    member r.Sum = r.Shown + r.Changed

    // F# adds public overloads with as many arguments, which it doesn't look up.
    member internal _.CompareTo(_: string) = 0

type HiddenRecord = private { Kept: int }

type Union =
    | One
    | Two of inner: int

    static let count = 0
    static member Count = count

type HiddenUnion =
    private
    | Three
    | Four

type Enumeration =
    | Low = 0
    | High = 1

type Interface =
    abstract Method: int -> int
    abstract Property: int with get, set

type Delegate = delegate of int -> int

[<Struct>]
type Structure =
    val X: int
    new(x) = { X = x }

exception Failed of reason: string

// An abbreviation declares none of what its target does.
type Abbreviated = Record

// An extension holder in the global namespace, whose member vals the pickle
// keeps in the CCU root, renamed so that only the pickle knows its logical
// name.
namespace global

[<System.Runtime.CompilerServices.Extension>]
type GlobalHolder =
    [<System.Runtime.CompilerServices.Extension; CompiledName("Physical")>]
    static member Equals(s: string, i: int) = 0
