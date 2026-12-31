/// Active patterns whose types a signature file gives.
module Pats.Signed

/// Takes one parameter, and its signature says so in the ordinary way.
val (|SigPlain|_|): p: int -> n: int -> int option

/// Takes one parameter, which the definition doesn't write.
val (|SigReturns|_|): p: int -> (int -> int option)

/// Only the signature says that using it is an error.
[<System.Obsolete("no", true)>]
val (|SigRejected|_|): p: int -> n: int -> int option

/// Takes one parameter, and the definition writes nothing.
val (|SigValue|_|): (int -> int -> int option)
