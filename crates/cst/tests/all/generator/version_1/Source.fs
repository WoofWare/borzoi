/// A file with many forms of declaration, type, pattern and expression.
module Some.``Source File``

open System
open System.Collections.Generic

[<AutoOpen>]
module private Nested =
    let inline add (x : int) (y : int) : int = x + y

    [<Literal>]
    let Name = "a \"name\" é"

/// A point, with a name for each part.
///
///   Indented, "quoted" and <b>not</b> é.
[<Struct ; CustomEquality ; NoComparison>]
type Point<'a when 'a : equality> =
    {
        X : 'a
        mutable Y : 'a option
        Z : Map<string, int * 'a[]>
    }

    override this.Equals (_ : obj) = false
    override this.GetHashCode () = 0

type Shape =
    | Circle of radius : float
    | Square of float * float
    /// <summary>Nothing.</summary>
    | Empty

    static member Default = Empty

type Colour =
    | Red = 0
    | Blue = 1

exception Failed of string * code : int

[<AbstractClass>]
type Base (seed : int) =
    let mutable state = seed
    abstract Next : unit -> int
    abstract Limit : int with get, set
    default _x.Next () = state

    member this.State
        with get () = state
        and set (value : int) = state <- value

    member val Count = 0 with get, private set

    interface IDisposable with
        member this.Dispose () = ()

type Handler = delegate of obj * EventArgs -> unit

let rec isEven (n : int) : bool = if n = 0 then true else isOdd (n - 1)

and isOdd n =
    match n with
    | 0 -> false
    | _ when n < 0 -> isEven -n
    | n -> isEven (n - 1)

let (|Even|Odd|) n = if n % 2 = 0 then Even else Odd

let numbers =
    [
        for i in 0..2..10 do
            if i <> 4 then
                yield i
    ]

let area (shape : Shape) : float =
    match shape with
    | Circle r -> Math.PI * r ** 2.0
    | Square (a, b) -> a * b
    | Empty -> 0.0

let work () =
    async {
        let! x = async { return 1uy }
        use _d = { new IDisposable with member _x.Dispose () = () }

        try
            do! Async.Sleep 1
            return Some (int x, 'c', @"verbatim", 1.5f, 3L, 0x1Fu)
        with
        | :? ArgumentException as e -> return raise (Failed (e.Message, 1))
        | _ -> return None
    }

let updated (p : Point<int>) =
    let q = { p with X = 3 ; Y = Some p.X }
    q.Y <- None
    let f = fun a (b, _) -> a :: b
    f 1 ([ 2 ], ()) |> List.map ((+) 1) |> ignore<int list>
    [| q.Z.["a"] |], lazy (typeof<int>), (q :> obj)

#nowarn "25"

type Range (low : int, high : int) =
    new (size : int) = Range (0, size) then printfn "%d" -size
    member inline _x.Size with get () = high - low

let private low, high = 0, 10

let fromHigh<'a, .. > (x : int) = ((-) high) x
