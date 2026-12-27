module X

type Box() =
    let mutable r = 0
    let mutable p = 0
    member _.R with get () = r and set (v: int) = r <- v
    member _.P with get () = p and set (v: int) = p <- v
    member _.M(x: int) = x
    member _.M(s: string) = s.Length
    member _.Named(original: int) = original

[<AbstractClass>]
type Shape() =
    abstract Area: unit -> float
    default _.Area() = 0.0

type U =
    | A
    | B of payload: int

type Rec = { F: int }

let f (original: int) = original
let g (x: int) = x
