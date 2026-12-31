namespace Lost

/// The parameters differ, and each function has documentation of its own.
module Sums =
    /// Adds integers.
    [<CompiledName("Add")>]
    let addInts (a: int) (b: int) = a + b

    /// Joins texts.
    [<CompiledName("Add")>]
    let addTexts (a: string) (b: string) = a + b

    /// Adds floats.
    [<CompiledName("Add")>]
    let addFloats (a: float) (b: float) = a + b

/// Only the results differ.
module Results =
    [<CompiledName("Length")>]
    let length (xs: int list) = List.length xs

    [<CompiledName("Length")>]
    let longLength (xs: int list) = int64 (List.length xs)

/// The definitions group their arguments differently.
module Groups =
    [<CompiledName("Join")>]
    let joinCurried (a: int) (b: string) = string a + b

    [<CompiledName("Join")>]
    let joinTupled (a: string, b: int) = a + string b

    [<CompiledName("Join")>]
    let joinLater (a: bool) = fun (b: bool) -> a && b

    [<CompiledName("Join")>]
    let joinUnit () = "nothing"

module Generics =
    [<CompiledName("Make")>]
    let makeOne (a: 'a) = [ a ]

    [<CompiledName("Make")>]
    let makePair (a: 'a * 'b) = [ a ]

    [<CompiledName("Make")>]
    let makeInt (a: int) = [ a ]

module Patterns =
    [<CompiledName("Check")>]
    let (|IsOver|_|) (limit: int) (n: int) = if n > limit then Some n else None

    [<CompiledName("Check")>]
    let (|IsBelow|_|) (limit: int64) (n: int) = if int64 n < limit then Some n else None

    [<CompiledName("Check")>]
    let (|IsBetween|_|) (low: string) (n: int) : int option = if n > low.Length then Some n else None

/// Some of them can't be used from another assembly.
module Hidden =
    [<CompiledName("Keep")>]
    let private keepSecret (a: int) = a

    [<CompiledName("Keep")>]
    let internal keepInternal (a: bool) = a

    [<CompiledName("Keep")>]
    let keepOpen (a: string) = keepSecret 1 |> string |> (+) a

module Extensions =
    type System.String with

        [<CompiledName("Grow")>]
        member s.GrowBy(n: int) = s + string n

        [<CompiledName("Grow")>]
        member s.GrowTo(n: int64) = s + string n

    [<CompiledName("Grow")>]
    let growBool (s: string) (b: bool) = s + string b

/// The attribute that the compiler writes a renamed function's name in, written
/// by hand.
module Lies =
    [<CompiledName("Tie"); CompilationSourceName("tieTexts")>]
    let tieInts (a: int) = a

    [<CompiledName("Tie"); CompilationSourceName("tieTexts")>]
    let tieTexts (a: string) = a

    [<CompiledName("Tie")>]
    let tieBools (a: bool) = a

    type System.String with

        [<CompiledName("Tie"); CompilationSourceName("zzz")>]
        member s.TieBytes() = 1uy

/// A function with the name that an extension member compiles to. Neither
/// method says which F# name it has.
module Dotted =
    type System.String with

        member s.Foo(n: int64) = s + string n
        static member Bar(n: int64) = string n

    let ``String.Foo`` (s: string) (n: int) = s.Length + n

    let ``String.Bar.Static`` (n: int) = n

/// Two methods that say they are `foo`.
module TwoClaims =
    type System.String with

        [<CompilationSourceName("foo")>]
        member s.Bar(n: int64) = s + string n

    [<CompiledName("String.Bar")>]
    let foo (s: string) (n: int) = s.Length + n

type Old() =
    member _.Baz() = "old"

/// A method of a type that says it has another name.
type Renamer() =
    inherit Old()

    [<CompiledName("Foo"); CompilationSourceName("zzz")>]
    member _.Baz() = 1

/// F# opens this module by itself, with the namespace.
[<AutoOpen>]
module Auto =
    [<CompiledName("Say")>]
    let sayInt (a: int) = string a

    [<CompiledName("Say")>]
    let sayText (a: string) = a

[<assembly: AutoOpen("Lost.Always")>]
do ()

module Always =
    [<CompiledName("Tell")>]
    let tellInt (a: int) = string a

    [<CompiledName("Tell")>]
    let tellText (a: string) = a
