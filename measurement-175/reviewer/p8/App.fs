module App
open Lib
let a = Ops.lenOf (V())
let b = Ops.w { keep 3 }
let c = task { let! x = Aw() in return x }
let d = ``Ops``.``plain``
let e = Tagged(Item1 = 1, other = "x")
let e2 = match e with Tagged(other = o) -> o | Item(Item = i) -> string i
let f = Gen.``Box`1``<int>()
let g = Gen.Box<int>()
let h = V().Run
          (x = 3)
type Lib.V with member v.Twice = v.Len * 2
let k = <@ Ops.plain @>
let l = nameof Ops.``odd name``
open type Lib.S
let m = Cfg
let n = {| Px = 1 |}
