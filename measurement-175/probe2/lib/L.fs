namespace Lib
type Builder() =
    member _.Bind(x: int option, f: int -> int option) = match x with Some v -> f v | None -> None
    member _.Return(x: int) = Some x
    member _.Zero() = Some 0
module B =
    let maybe = Builder()
type Vec(a: int[]) =
    member _.Item with get (i: int) = a.[i] and set (i: int) (v: int) = a.[i] <- v
    member _.GetSlice(s: int option, e: int option) = a
    member _.GetEnumerator() = (Seq.ofArray a).GetEnumerator()
    static member (+) (x: Vec, y: Vec) = x
    static member op_Implicit (x: Vec) : int = 1
    interface System.IDisposable with member _.Dispose() = ()
type Seven = Seven
    with static member op_Explicit (_: Seven) : int = 7
[<Struct>]
type P = { X : int; Y : int }
type Limit2Attribute() = inherit System.Attribute()
type D = delegate of int -> int
type E() =
    let ev = Event<int>()
    [<CLIEvent>] member _.Changed = ev.Publish
module Hidden =
    let internal secret = 1
    let ``odd name`` = 2
