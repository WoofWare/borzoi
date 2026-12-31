module Lib.Sig
val limit : int
val over : renamed: int -> int
type T =
    new : unit -> T
    member M : x: int -> int
    member M : s: string -> int
    member P : int with get, set
type R = { Field : int }
type U = | CaseA | CaseB of int
