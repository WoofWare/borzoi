module App.Use
open Lib
let a = B.maybe { let! x = Some 1
                  return x }
let v = new Vec([|1|])
let b = v.[0]
let b2 = v[0]
v.[0] <- 2
let c = v.[0..1]
let d = v + v
let e : int = v
let f () = for i in v do ignore i
let g () = use w = new Vec([||]) in ()
let h = int Seven
let p = { X = 1; Y = 2 }
let p2 = { p with X = 3 }
let i = [p] |> List.map _.X
[<Limit2Attribute>]
let j = 1
let k = D(fun x -> x)
E().Changed.Add ignore
let l = Hidden.``odd name``
let m = nameof Hidden.``odd name``
