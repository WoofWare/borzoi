module Pats.Signed

let (|SigPlain|_|) (p: int) (n: int) = if n > p then Some n else None

let (|SigReturns|_|) (p: int) = fun (n: int) -> if n > p then Some n else None

let (|SigValue|_|) : int -> int -> int option =
    fun p n -> if n > p then Some n else None

let (|SigRejected|_|) (p: int) (n: int) = if n > p then Some n else None
