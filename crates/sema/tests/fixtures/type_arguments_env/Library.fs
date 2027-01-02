namespace Lib

/// A name says how many type parameters the function takes.
module Functions =
    let none (a: int) = a
    let one (a: 'a) = a
    let two (a: 'a) (b: 'b) = (a, b)
    let three (a: 'a) (b: 'b) (c: 'c) = (a, b, c)
    let oneWritten<'a> (a: 'a) = a
    let twoWritten<'a, 'b> (a: 'a) (b: 'b) = (a, b)
    let oneUnused<'a> (a: int) = a
    let twoUnused<'a, 'b> (a: bool) = a
    let oneValue<'a> = typeof<'a>
    let noneValue = 1
    let mutable noneMutable = 1
    let oneResult () : 'a list = []
    let oneInline a = a
    let inline twoMember (a: ^a) = a + a
    let oneCompared (a: 'a when 'a: comparison) = a

    [<CompiledName("Renamed")>]
    let twoRenamed (a: 'a) (b: 'b) = (a, b)

    [<Literal>]
    let noneLiteral = 1

/// These take units of measure, which the compiled methods don't have.
module Measures =
    [<Measure>]
    type m

    let none (a: float<m>) = a
    let one (a: float<'u>) = a
    let two (a: float<'u>) (b: 'a) = (a, b)
    let twoBoth (a: float<'u>) (b: float<'v>) = a * b
    let oneUnused<[<Measure>] 'u> (a: int) = a
    let oneBeside (a: 'a) (b: float<m>) = (a, b)

type Distance = float<Measures.m>

module Aliased =
    let none (a: Distance) = a
    let one (a: 'a) (b: Distance) = (a, b)

type Methods() =
    static member None(a: int) = a
    static member One(a: 'a) = a
    static member Two(a: 'a, b: 'b) = (a, b)
    static member OneWritten<'a>(a: 'a) = a
    static member OneMeasure(a: float<'u>) = a
    static member Property = 1

type Generic<'t>() =
    static member None(a: 't) = a
    static member One(a: 't, b: 'a) = (a, b)
