namespace Rival

type List<'T> = { RivalList : 'T }

type StringFormat<'T> = { RivalFormat : 'T }

module List =
    let map (f : int -> int) (xs : int list) = "Rival"

[<AutoOpen>]
module Values =
    let id (x : int) = "Rival"

    let Map (xs : (int * int) list) = "Rival"

    type Outcome =
        | Ok of int
        | Bad

    let (|KeyValue|) (x : int) = (x, x)
