// Each function and member says what it is in a `[<Description>]`, which the compiler
// writes on its own method. That is how the tests know whose each method is.
namespace Lost

open System.ComponentModel

/// The parameters differ, and each function has documentation of its own.
module Sums =
    /// Adds integers.
    [<CompiledName("Add")>]
    [<Description("addInts")>]
    let addInts (a: int) (b: int) = a + b

    /// Joins texts.
    [<CompiledName("Add")>]
    [<Description("addTexts")>]
    let addTexts (a: string) (b: string) = a + b

    /// Adds floats.
    [<CompiledName("Add")>]
    [<Description("addFloats")>]
    let addFloats (a: float) (b: float) = a + b

/// Only the results differ.
module Results =
    [<CompiledName("Length")>]
    [<Description("length")>]
    let length (xs: int list) = List.length xs

    [<CompiledName("Length")>]
    [<Description("longLength")>]
    let longLength (xs: int list) = int64 (List.length xs)

/// The definitions group their arguments differently.
module Groups =
    [<CompiledName("Join")>]
    [<Description("joinCurried")>]
    let joinCurried (a: int) (b: string) = string a + b

    [<CompiledName("Join")>]
    [<Description("joinTupled")>]
    let joinTupled (a: string, b: int) = a + string b

    [<CompiledName("Join")>]
    [<Description("joinLater")>]
    let joinLater (a: bool) = fun (b: bool) -> a && b

    [<CompiledName("Join")>]
    [<Description("joinUnit")>]
    let joinUnit () = "nothing"

/// F# writes each of these tuples in its own way, and the last isn't one.
module Tuples =
    [<CompiledName("Pack")>]
    [<Description("packPlain")>]
    let packPlain (a: int) = (a, "")

    [<CompiledName("Pack")>]
    [<Description("packStruct")>]
    let packStruct (a: int) = struct (a, "")

    [<CompiledName("Pack")>]
    [<Description("packLong")>]
    let packLong (a: int) = (a, a, a, a, a, a, a, a, 'c')

    [<CompiledName("Pack")>]
    [<Description("packOne")>]
    let packOne (a: int) = System.Tuple<int> a

    /// It has no value that F# can show.
    [<Literal>]
    let Nothing: string = null

/// What a use of each function has to keep to, which its method alone doesn't say.
module Rules =
    [<CompiledName("Rule")>]
    [<Description("ruleNone")>]
    let ruleNone (a: 'a) = 1

    [<CompiledName("Rule")>]
    [<Description("ruleEquality")>]
    let ruleEquality (a: 'a when 'a: equality) = a = a

    [<CompiledName("Rule"); RequiresExplicitTypeArguments>]
    [<Description("ruleExplicit")>]
    let ruleExplicit<'a> (a: 'a) = 1.5

/// Only whether an argument is by reference tells them apart.
module References =
    [<CompiledName("Read")>]
    [<Description("readValue")>]
    let readValue (a: int) = a

    [<CompiledName("Read")>]
    [<Description("readReference")>]
    let readReference (a: byref<int>) = a

    [<CompiledName("Read")>]
    [<Description("readBoth")>]
    let readBoth (a: inref<int>, b: byref<string>) = b.Length + a

    [<CompiledName("Write")>]
    [<Description("writeOut")>]
    let writeOut (a: outref<int * string>) = a <- (1, "one")

    [<CompiledName("Write")>]
    [<Description("writeMarked")>]
    let writeMarked ([<System.Runtime.InteropServices.Out>] a: byref<int list>) = a <- [ 1 ]

    [<CompiledName("Write")>]
    [<Description("writeValue")>]
    let writeValue (a: int * string) = ignore a

/// Each writes one argument, and takes two.
module Returns =
    [<CompiledName("Back")>]
    [<Description("backInt")>]
    let backInt (a: int) : int -> int = id (fun b -> a + b)

    [<CompiledName("Back")>]
    [<Description("backText")>]
    let backText (a: string) : string -> int = id (fun b -> a.Length + b.Length)

/// The compiled types don't have the units of measure.
module Measures =
    [<Measure>]
    type m

    type Distance = float<m>

    [<CompiledName("Walk")>]
    [<Description("walkMetres")>]
    let walkMetres (a: float<m>) = a

    [<CompiledName("Walk")>]
    [<Description("walkDistance")>]
    let walkDistance (a: Distance) = (a, 1)

    [<CompiledName("Walk")>]
    [<Description("walkPlain")>]
    let walkPlain (a: float) = 1

    [<CompiledName("Walk")>]
    [<Description("walkAny")>]
    let walkAny (a: float<'u>) = [ a ]

    // Its method has the types of `walkMetres`'s.
    [<CompiledName("Walk")>]
    [<Description("walkTyped")>]
    let walkTyped<'a> (a: float) = a

/// Neither method has a parameter.
module Empty =
    [<CompiledName("Ask")>]
    [<Description("askUnit")>]
    let askUnit () = 1

    [<CompiledName("Ask")>]
    [<Description("askType")>]
    let askType<'a> = typeof<'a>

    [<CompiledName("Ask")>]
    [<Description("askText")>]
    let askText () = "one"

module Operators =
    [<CompiledName("Plus")>]
    [<Description("op_PlusPlusPlus")>]
    let (+++) (a: int) (b: int) = a + b

    [<CompiledName("Plus")>]
    [<Description("op_PlusMinusMinus")>]
    let (+--) (a: string) (b: string) = a + b

/// F# reports each use of all but the last.
module Marked =
    [<CompiledName("Mark"); System.Obsolete("old")>]
    [<Description("markOld")>]
    let markOld (a: int) = a

    [<CompiledName("Mark"); CompilerMessage("note", 12345)>]
    [<Description("markNoted")>]
    let markNoted (a: string) = a

    [<CompiledName("Mark"); Experimental("new")>]
    [<Description("markNew")>]
    let markNew (a: char) = a

    [<CompiledName("Mark")>]
    [<Description("markNone")>]
    let markNone (a: bool) = a

/// Their type parameters must be ones that not every type is.
module Constraints =
    [<CompiledName("Need")>]
    [<Description("needComparison")>]
    let needComparison (a: 'a when 'a: comparison) = a

    [<CompiledName("Need")>]
    [<Description("needStruct")>]
    let needStruct (a: 'a when 'a: struct) = 1

    [<CompiledName("Need")>]
    [<Description("needNull")>]
    let needNull (a: 'a when 'a: null) = 'c'

module Inline =
    [<CompiledName("NeedMember")>]
    [<Description("needAdd")>]
    let inline needAdd (a: ^a) = a + a

    [<CompiledName("NeedMember")>]
    [<Description("needNothing")>]
    let needNothing (a: 'a) = "s"

/// F# rejects any use of these, but for the second of each pair.
module Rejected =
    [<CompiledName("Refuse"); CompilerMessage("no", 12345, IsError = true)>]
    [<Description("refuseAny")>]
    let refuseAny (a: 'a) = "any"

    [<CompiledName("Refuse")>]
    [<Description("refuseNot")>]
    let refuseNot (a: int) = a

    [<CompiledName("Gone"); System.Obsolete("gone", true)>]
    [<Description("goneAny")>]
    let goneAny (a: 'a) = "any"

    [<CompiledName("Gone")>]
    [<Description("goneNot")>]
    let goneNot (a: int) = a

/// The first two have methods with one parameter, and the others with two.
module Shapes =
    [<CompiledName("Mix")>]
    [<Description("mixInt")>]
    let mixInt (a: int) = a

    [<CompiledName("Mix")>]
    [<Description("mixText")>]
    let mixText (a: string) = a

    [<CompiledName("Mix")>]
    [<Description("|Mixed|_|")>]
    let (|Mixed|_|) (a: int) (b: int) = if a = b then Some a else None

    [<CompiledName("Mix")>]
    [<Description("mixTwo")>]
    let mixTwo (a: string) (b: int) = a

/// Their names could be those of cases.
module Capitals =
    [<CompiledName("Capital")>]
    [<Description("First")>]
    let First (a: int) = a

    [<CompiledName("Capital")>]
    [<Description("Second")>]
    let Second (a: string) = a

module Generics =
    [<CompiledName("Make")>]
    [<Description("makeOne")>]
    let makeOne (a: 'a) = [ a ]

    [<CompiledName("Make")>]
    [<Description("makePair")>]
    let makePair (a: 'a * 'b) = [ a ]

    [<CompiledName("Make")>]
    [<Description("makeInt")>]
    let makeInt (a: int) = [ a ]

module Patterns =
    [<CompiledName("Check")>]
    [<Description("|IsOver|_|")>]
    let (|IsOver|_|) (limit: int) (n: int) = if n > limit then Some n else None

    [<CompiledName("Check")>]
    [<Description("|IsBelow|_|")>]
    let (|IsBelow|_|) (limit: int64) (n: int) = if int64 n < limit then Some n else None

    [<CompiledName("Check")>]
    [<Description("|IsBetween|_|")>]
    let (|IsBetween|_|) (low: string) (n: int) : int option = if n > low.Length then Some n else None

    /// Each writes one argument, and takes two.
    [<CompiledName("Measure")>]
    [<Description("|IsUnder|_|")>]
    let (|IsUnder|_|) (limit: string) : int -> unit option =
        id (fun n -> if n < limit.Length then Some() else None)

    [<CompiledName("Measure")>]
    [<Description("|IsAbove|_|")>]
    let (|IsAbove|_|) (limit: int) : int -> unit option = id (fun n -> if n > limit then Some() else None)

/// Some of them can't be used from another assembly.
module Hidden =
    [<CompiledName("Keep")>]
    [<Description("keepSecret")>]
    let private keepSecret (a: int) = a

    [<CompiledName("Keep")>]
    [<Description("keepInternal")>]
    let internal keepInternal (a: bool) = a

    [<CompiledName("Keep")>]
    [<Description("keepOpen")>]
    let keepOpen (a: string) = keepSecret 1 |> string |> (+) a

/// The internal ones have no F# name here, and have their documentation.
module Documented =
    /// An int.
    [<CompiledName("Note")>]
    [<Description("noteInt")>]
    let noteInt (a: int) = a

    /// A bool.
    [<CompiledName("Note")>]
    [<Description("noteBool")>]
    let internal noteBool (a: bool) = a

    /// A string.
    [<CompiledName("Note")>]
    [<Description("noteText")>]
    let noteText (a: string) = a

    /// A char.
    [<CompiledName("Note")>]
    [<Description("noteChar")>]
    let internal noteChar (a: char) = a

module Extensions =
    type System.String with

        [<CompiledName("Grow")>]
        [<Description("member GrowBy")>]
        member s.GrowBy(n: int) = s + string n

        [<CompiledName("Grow")>]
        [<Description("member GrowTo")>]
        member s.GrowTo(n: int64) = s + string n

    [<CompiledName("Grow")>]
    [<Description("growBool")>]
    let growBool (s: string) (b: bool) = s + string b

/// The attribute that the compiler writes a renamed function's name in, written
/// by hand too. The compiler's own is the last.
module Lies =
    [<CompiledName("Tie"); CompilationSourceName("tieTexts")>]
    [<Description("tieInts")>]
    let tieInts (a: int) = a

    [<CompiledName("Tie"); CompilationSourceName("tieInts")>]
    [<Description("tieTexts")>]
    let tieTexts (a: string) = a

    [<CompiledName("Tie")>]
    [<Description("tieBools")>]
    let tieBools (a: bool) = a

/// The compiler renames neither `Post`, so the one attribute is a lie, and
/// would swap them.
module Swapped =
    type System.String with

        [<Description("member Post")>]
        member s.Post(n: int64) = s + string n

    [<CompilationSourceName("Post")>]
    [<Description("String.Post")>]
    let ``String.Post`` (s: string) (n: int) = s.Length + n

/// A function with the name that an extension member compiles to. Neither
/// method says which F# name it has.
module Dotted =
    type System.String with

        [<Description("member Foo")>]
        member s.Foo(n: int64) = s + string n
        [<Description("member Bar")>]
        static member Bar(n: int64) = string n

    [<Description("String.Foo")>]
    let ``String.Foo`` (s: string) (n: int) = s.Length + n

    [<Description("String.Bar.Static")>]
    let ``String.Bar.Static`` (n: int) = n

/// Two methods that say they are `foo`.
module TwoClaims =
    type System.String with

        [<CompilationSourceName("foo")>]
        [<Description("member Bar")>]
        member s.Bar(n: int64) = s + string n

    [<CompiledName("String.Bar")>]
    [<Description("foo")>]
    let foo (s: string) (n: int) = s.Length + n

/// Two overloads of one extension member. One has its compiled name by itself,
/// and the other is given it.
module Overloads =
    type System.String with

        [<Description("member Bar")>]
        member s.Bar(n: int64) = s + string n

        [<CompiledName("String.Bar")>]
        [<Description("member Bar")>]
        member s.Bar(n: int) = s.Length + n

/// F# opens this module by itself, with the namespace.
[<AutoOpen>]
module Auto =
    [<CompiledName("Say")>]
    [<Description("sayInt")>]
    let sayInt (a: int) = string a

    [<CompiledName("Say")>]
    [<Description("sayText")>]
    let sayText (a: string) = a

[<assembly: AutoOpen("Lost.Always")>]
do ()

module Always =
    [<CompiledName("Tell")>]
    [<Description("tellInt")>]
    let tellInt (a: int) = string a

    [<CompiledName("Tell")>]
    [<Description("tellText")>]
    let tellText (a: string) = a
