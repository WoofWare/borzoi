module App.Use
open Lib
open Lib.Vals
let a = Sig.limit
let b = Sig.over 3
let t = Sig.T()
let c = t.M 1 + t.M "x"
let d = t.P
t.P <- 4
let e : Sig.R = { Field = 1 }
let e2 = e.Field
let f = match Sig.CaseB 1 with Sig.CaseA -> 0 | Sig.U.CaseB n -> n
let g : Box = { Item1 = 1 }
let h : Box<int> = { Item2 = 1 }
let i = Circle 1.0
let i2 = i.IsCircle
let j = original 1
let k = match 3 with Even -> 0 | Odd -> 1
let l = match 3 with Div 2 n -> n | _ -> 0
let m = 1 +. 2
let n = match 5 with Lit -> 1 | _ -> 0
cell <- 2
let o = try raise (Oops "x") with Oops s -> s.Length
let p = 1.0<kg>
let q = twice 2
let r = C()
let r2 = C 3
let s = r.Over 1 + r.Over(1, 2) + r.Over "x"
let u = r.Auto
r.Auto <- 3
let v = r.Prop + r.Virt 1
let w = C.Make()
[<Limit>]
let x = Colour.Red
let y = "a".Shout()
let z : Abbrev = 1
let circ = { new C(1) with override _.Virt q = q }
let named = Circle(radius = 1.0)
