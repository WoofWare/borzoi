module M
open System.Runtime.CompilerServices
[<Extension>]
type E =
    [<Extension; CompiledName("Yell")>]
    static member Shout(s: string, i: int) = 0L
let mid = 1
let a1 = "abc".Shout(1)
let a2 = "abc".Yell(1)
