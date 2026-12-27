module P
module X =
    let Y = 1
type X() =
    static member Y = "s"
let a () = X.Y
let b () = X()
