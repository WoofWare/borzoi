module App.Use
open Lib
open Lib.Ops
open Lib.Mark
let a1 = Mid.Alias()
let a2 : Mid.Alias = AliasC 3
let a3 = a1.Named(count = 3)
let a4 = C(n = 3)
let a5 = { new Mid.IA with member _.Go x = x }
let a6 = Mid.DA(fun x -> x)
[<Mid.OpsAlias(q = 1, Extra = 2)>]
let a7 = 1
[<LimAlias 3>]
let a8 = 1
let b1 = Circle(radius = 1.0)
let b2 = b1.IsCircle
let b3 = try raise (Oops "x") with Oops(msg = m) -> m
let b4 = try raise (Mid.Oops2 "x") with Mid.Oops2 m -> m
let b5 (e: exn) = match e with :? Oops as o -> o.msg | _ -> ""
let c1 = Idx().[3]
let c2 = Idx2()[3]
Idx2().[3] <- 4
let c3 = builder { keep 2 }
let c4 = 5Q
let c5 = 0Q + 1Q
let d1 = Foo.make ()
let d2 = "a"?foo
"a"?foo <- 3
let d3 = %%"x"
let d4 = -."x"
let d5 = 2 .* 3
let d6 = match 3 with Even -> 1 | Odd -> 2
let d7 = Ops.(|Even|Odd|) 3
let d8 = Ops.(| Even | Odd |) 3
let d9 = match "a" with Parse n -> n | _ -> 1
let e1 = lenOf { X = 1; Y = 2 }
let e2 = { X = 1; Y = 2 }
let e3 = { e2 with Mid.QA.X = 3 }
let f1 = 3<stone>
let f2 = Lib.``Ops``.sum 1 2
let f3 = global.Lib.Ops.sum 1 2
let f4 = Ops.op_DotMultiply 1 2
Ev().add_Changed(fun _ _ -> ())
let f5 = a1.get_Prop()
a1.set_Auto 3
let f6 = Ops . sum 1 2
let f7 = C.
            Make()
let f8 = nameof C
let f9 = typeof<Mid.Alias>
let g1 = match 7 with Mark.Big -> 1 | _ -> 0
let g2 = $"{Ops.sum 1 2}"
type Sub() = inherit Mid.Alias()
let g3 = C(Auto = 3)
let g4 = C.Make
let g5 = Color.Blue
let g6 = b1.get_IsCircle()
