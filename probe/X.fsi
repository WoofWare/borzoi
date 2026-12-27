module X

type Box =
    new: unit -> Box
    member R: int with set
    member P: int with get, set
    member M: x: int -> int
    member M: s: string -> int
    member Named: renamed: int -> int

[<AbstractClass>]
type Shape =
    new: unit -> Shape
    abstract Area: unit -> float
    default Area: unit -> float

type U =
    | A
    | B of payload: int

type Rec = { F: int }

val f: other: int -> int
val g: int -> int
