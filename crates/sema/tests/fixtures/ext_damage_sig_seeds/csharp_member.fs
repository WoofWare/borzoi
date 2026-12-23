module A
open System.Runtime.CompilerServices
[<Extension>]
type E =
    [<Extension>]
    static member Shout(s: string, i: int) = 0L
[<Extension>]
let Loud (s: string) = 1
let mid = 1
