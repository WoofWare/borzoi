module A
open System.Runtime.CompilerServices
[<Extension>]
type E =
    [<Extension>]
    static member Shout: s: string * i: int -> int64
    static member Plain: s: string -> int
val mid: int
