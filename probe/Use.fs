module Use

let b = X.Box()
b.R <- 1
b.P <- b.P + 1
let m = b.M 1 + b.M "s" + b.Named(renamed = 2)
let s = { new X.Shape() with member _.Area() = 1.0 }
let u = X.B 3
let r: X.Rec = { F = 1 }
let v = X.f 1 + X.g (r.F)
match u with
| X.A -> ()
| X.B payload -> ignore payload
