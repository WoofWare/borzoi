module A
module private Helpers =
    let (|OneOf|_|) (set: string list) (str: string) = if List.contains str set then Some() else None
open Helpers
type T private() =
    static member F (missing: string list) (text: string) =
        match text.Trim() with
        | OneOf missing -> 1
        | _ -> 2
let g (missing: string list) (text: string) =
    match text with
    | OneOf missing -> 1
    | _ -> 2
