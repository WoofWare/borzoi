module A
open System.Runtime.CompilerServices
[<Extension>]
type E =
    [<Extension>]
    static member Shout: s: string * i: int -> int64
[<Extension>]
val Loud: s: string -> int
val mid: int
