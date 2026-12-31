module Lib.Sig
let limit = 2
let over (original: int) = original
type T() =
    let mutable p = 0
    member _.M(x: int) = x
    member _.M(s: string) = s.Length
    member _.P with get () = p and set v = p <- v
type R = { Field : int }
type U = | CaseA | CaseB of int
