module A
let (|MoreThan|_|) name most = function
    | (n, xs) when List.length xs > most && n = name -> Some ()
    | _ -> None
let check (name: string) (count: int) call =
    match call with
    | MoreThan name count -> true
    | _ -> false
