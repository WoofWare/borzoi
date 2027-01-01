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

// F# adds a second `Module` to the name of this one, because a type has the name.
type LoggingModule = { Level: int }

module LoggingModule =
    let create level = { Level = level }

// OpenedType.dll forwards this module here, and has an attribute that opens it in every
// file.
module Forwarded =
    let moved = 1
    type MovedType = { M: int }

    module Deeper =
        let deeper = 2

// F# adds no `Module` to the name of a namespace, so these are two. It opens neither for
// the other.
namespace Existence.Suffix

type InShort() = class end

module HeldInShort =
    let held = 1

namespace Existence.SuffixModule

type InLong() = class end

module HeldInLong =
    let held = 1

// The attribute opens the second of these in every file, and not the first.
namespace Existence.Lent

type InShortLent() = class end

namespace Existence.LentModule

type InLongLent() = class end

[<assembly: AutoOpen("Existence.LentModule")>]
do ()

// Wherever this namespace is open, so are the static members of the type.
namespace Existence.OpenType

[<AutoOpen>]
type AutoOpened =
    static member Lent = 1

// Each kind of value that F# finds in a module, and of union case, public and
// hidden.
namespace Existence.Names

module Values =
    let plain = 1
    let internal hidden = 2
    let private (++) (a: int) (b: int) = a + b
    let (|Even|Odd|) n = if n % 2 = 0 then Even else Odd
    let ``two words`` = 3
    let first, second = 4, 5

    [<Literal>]
    let Constant = 6

    [<CompiledName("Renamed")>]
    let original = 7

    // Neither member is a value of the module.
    type System.String with
        member s.Extended = s.Length

    type Inner() =
        member _.Member = 8

type Cases =
    | One
    | Two of inner: int

    static let count = 0
    static member NotACase = count

type HiddenCases =
    private
    | Three
    | Four

// An extension holder in the global namespace, whose member vals the pickle
// keeps in the CCU root, renamed so that only the pickle knows its logical
// name.
namespace global

[<System.Runtime.CompilerServices.Extension>]
type GlobalHolder =
    [<System.Runtime.CompilerServices.Extension; CompiledName("Physical")>]
    static member Equals(s: string, i: int) = 0

// The class's signature uses `Level` in an attribute's argument without a
// declaration of it (#2540).
namespace Existence.Defaults

open System.Runtime.InteropServices

type Level =
    | Low = 1
    | High = 2

[<Interface>]
type IPrinter =
    abstract Print: s: string * [<Optional; DefaultParameterValue(Level.High)>] level: Level -> unit

type Printer() =
    interface IPrinter with
        member _.Print(s, level) = ()
