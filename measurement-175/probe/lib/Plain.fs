namespace Lib
type Box = { Item1 : int }
type Box<'T> = { Item2 : 'T }
type Shape =
    | Circle of radius: float
    | Square
module Vals =
    [<CompiledName("Renamed")>]
    let original (x: int) = x + 1
    let (|Even|Odd|) n = if n % 2 = 0 then Even else Odd
    let (|Div|_|) d n = if n % d = 0 then Some n else None
    let (+.) a b = a + b + 1
    [<Literal>]
    let Lit = 5
    let mutable cell = 1
    exception Oops of string
    [<Measure>] type kg
    let inline twice x = x + x
type C(n: int) =
    new () = C 0
    member _.Over(x: int) = x
    member _.Over(x: int, y: int) = x + y
    member _.Over(x: string) = x.Length
    member val Auto = 1 with get, set
    member _.Prop = n
    static member Make () = C 1
    abstract Virt : int -> int
    default _.Virt x = x
type LimitAttribute() = inherit System.Attribute()
type Colour = Red = 1 | Green = 2
[<AutoOpen>]
module Ext =
    type System.String with
        member s.Shout () = s.ToUpper()
type Abbrev = int
