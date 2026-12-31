namespace Lib
type V() =
    member _.Len = 3
    member _.Run (x: int) = x
type W() =
    member _.Yield (x: unit) = 0
    [<CustomOperation("keep")>]
    member _.Filter(xs: int, x: int) = xs + x
    member _.Quote x = x
type Aw() =
    member _.GetAwaiter () = System.Threading.Tasks.Task.FromResult(1).GetAwaiter()
module Ops =
    let inline lenOf (x: ^a) = (^a : (member Len : int) x)
    let w = W()
    let ``odd name`` = 1
    let ``plain`` = 2
type Pt = { Px : int }
type U = | Item of Item : int | Tagged of int * other: string
type private Hid() = class end
type S = static member val Cfg = 1 with get, set
module Gen =
    type Box<'T>() = class end
    type Box() = class end
