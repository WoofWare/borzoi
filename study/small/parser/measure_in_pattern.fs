module A
[<Measure>] type bit
let f x =
    match x with
    | Some 64<bit> -> 1
    | _ -> 2
