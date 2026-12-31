namespace Lib
open System
type C(n: int) =
    new () = C 0
    member _.Named(count: int) = count
    member val Auto = 1 with get, set
    member _.Prop = n
    static member Make () = C 1
type AliasC = C
type Shape =
    | Circle of radius: float
    | Square
exception Oops of msg: string
type LimitAttribute(q: int) =
    inherit Attribute()
    member val Extra = 0 with get, set
type LimAlias = LimitAttribute
type Q =
    { X : int; Y : int }
    member q.Len = q.X
type Idx() =
    member _.Item with get (i: int) = i
[<Reflection.DefaultMember("Lookup")>]
type Idx2() =
    member _.Lookup with get (i: int) = i and set (i: int) (v: int) = ()
type QBuilder() =
    member _.Yield x = [x]
    member _.Zero () = []
    [<CustomOperation("keep")>]
    member _.Filter(xs: 'a list, x: 'a) = x :: xs
type Ev() =
    let ev = Event<EventHandler, EventArgs>()
    [<CLIEvent>] member _.Changed = ev.Publish
module NumericLiteralQ =
    let FromZero () = 0
    let FromOne () = 1
    let FromInt32 (n: int) = n * 2
type Foo = { Z : int }
module Foo =
    let make () = { Z = 1 }
module Ops =
    let (?) (o: string) (n: string) = o + n
    let (?<-) (o: string) (n: string) (v: int) = ()
    let (~%%) (x: string) = x
    let (~-.) (x: string) = x
    let (.*) a b = a * b + 1
    let (|Even|Odd|) n = if n % 2 = 0 then Even else Odd
    let (|Parse|_|) (s: string) = Some s.Length
    let inline lenOf (x: ^a) = (^a : (member Len : int) x)
    let builder = QBuilder()
    let sum (first: int) (second: int) = first + second
module Mark =
    [<Measure>] type kg
    [<Measure>] type stone = kg
    [<Literal>]
    let Big = 7
type Color = Red = 0 | Blue = 1
type Del = delegate of int -> int
type IFace = abstract Go : int -> int
