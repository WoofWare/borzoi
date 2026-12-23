module M
type System.String with
    [<CompiledName("Yell")>]
    member s.Shout(i: int) = 0L
let mid = 1
let a1 = "abc".Shout(1)
let a2 = "abc".Yell(1)
