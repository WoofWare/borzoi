[<AutoOpen>]
module N.Shims
module Result =
    let map (f: int -> int) (x: int) = f x
