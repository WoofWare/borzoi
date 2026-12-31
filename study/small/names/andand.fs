module A
let f a b = a && b
let g (x: obj) = isNull x || x.Equals 1
let h a b = if a && b then 1 else 2
let i xs = xs |> List.map (fun x -> x && true)
let j x = match x with y when y > 1 && y < 3 -> 1 | _ -> 2
type T() =
    member _.M(a, b) = a && b
