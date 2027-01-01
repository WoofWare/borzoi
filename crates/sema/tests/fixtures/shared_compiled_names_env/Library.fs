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

/// F# writes each of these tuples in its own way, and the last isn't one.
module Tuples =
    [<CompiledName("Pack")>]
    let packPlain (a: int) = (a, "")

    [<CompiledName("Pack")>]
    let packStruct (a: int) = struct (a, "")

    [<CompiledName("Pack")>]
    let packLong (a: int) = (a, a, a, a, a, a, a, a, 'c')

    [<CompiledName("Pack")>]
    let packOne (a: int) = System.Tuple<int> a

    /// It has no value that F# can show.
    [<Literal>]
    let Nothing: string = null

/// What a use of each function has to keep to, which its method alone doesn't say.
module Rules =
    [<CompiledName("Rule")>]
    let ruleNone (a: 'a) = 1

    [<CompiledName("Rule")>]
    let ruleEquality (a: 'a when 'a: equality) = a = a

    [<CompiledName("Rule"); CompilerMessage("no", 12345, IsError = true)>]
    let ruleMessage (a: 'a) = "message"

    [<CompiledName("Rule"); RequiresExplicitTypeArguments>]
    let ruleExplicit<'a> (a: 'a) = 1.5

/// Only whether an argument is by reference tells them apart.
module References =
    [<CompiledName("Read")>]
    let readValue (a: int) = a

    [<CompiledName("Read")>]
    let readReference (a: byref<int>) = a

    [<CompiledName("Read")>]
    let readBoth (a: inref<int>, b: byref<string>) = b.Length + a

    [<CompiledName("Write")>]
    let writeOut (a: outref<int * string>) = a <- (1, "one")

    [<CompiledName("Write")>]
    let writeMarked ([<System.Runtime.InteropServices.Out>] a: byref<int list>) = a <- [ 1 ]

    [<CompiledName("Write")>]
    let writeValue (a: int * string) = ignore a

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

/// The internal ones have no F# name here, and have their documentation.
module Documented =
    /// An int.
    [<CompiledName("Note")>]
    let noteInt (a: int) = a

    /// A bool.
    [<CompiledName("Note")>]
    let internal noteBool (a: bool) = a

    /// A string.
    [<CompiledName("Note")>]
    let noteText (a: string) = a

    /// A char.
    [<CompiledName("Note")>]
    let internal noteChar (a: char) = a

module Extensions =
    type System.String with

        [<CompiledName("Grow")>]
        member s.GrowBy(n: int) = s + string n

        [<CompiledName("Grow")>]
        member s.GrowTo(n: int64) = s + string n

    [<CompiledName("Grow")>]
    let growBool (s: string) (b: bool) = s + string b

/// The attribute that the compiler writes a renamed function's name in, written
/// by hand too. The compiler's own is the last.
module Lies =
    [<CompiledName("Tie"); CompilationSourceName("tieTexts")>]
    let tieInts (a: int) = a

    [<CompiledName("Tie"); CompilationSourceName("tieInts")>]
    let tieTexts (a: string) = a

    [<CompiledName("Tie")>]
    let tieBools (a: bool) = a

/// The compiler renames neither `Post`, so the one attribute is a lie, and
/// would swap them.
module Swapped =
    type System.String with

        member s.Post(n: int64) = s + string n

    [<CompilationSourceName("Post")>]
    let ``String.Post`` (s: string) (n: int) = s.Length + n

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

/// Two overloads of one extension member. One has its compiled name by itself,
/// and the other is given it.
module Overloads =
    type System.String with

        member s.Bar(n: int64) = s + string n

        [<CompiledName("String.Bar")>]
        member s.Bar(n: int) = s.Length + n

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
