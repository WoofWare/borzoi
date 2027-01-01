/// In a name such as `W1T2`, the first number is how many parameters the
/// definition writes, and the second how many the pattern's type takes. `id`
/// keeps F# from taking the arguments of the lambda in it for ones that the
/// definition writes.
module Pats.Patterns

type One = int -> int option

let (|W0T1|_|) (p: int) : int -> int option = id (fun n -> Some(n + p))
let (|W0T2|_|) (p: int) : int -> int -> int option = id (fun q n -> Some(n + p + q))
let (|W0T3|_|) (p: int) : int -> int -> int -> int option = id (fun q s n -> Some(n + p + q + s))
let (|W1T2|_|) (p: int) (q: int) : int -> int option = id (fun n -> Some(n + p + q))
let (|W1T3|_|) (p: int) (q: int) : int -> int -> int option = id (fun s n -> Some(n + p + q + s))
let (|W2T3|_|) (p: int) (q: int) (s: int) : int -> int option = id (fun n -> Some(n + p + q + s))

/// These write every parameter.
let (|W1T1|_|) (p: int) (n: int) : int option = Some(n + p)
let (|W2T2|_|) (p: int) (q: int) (n: int) : int option = Some(n + p + q)

/// These write none of their arguments.
let (|V1|_|) : int -> int -> int option = id (fun p n -> Some(n + p))
let (|V2|_|) : int -> int -> int -> int option = id (fun p q n -> Some(n + p + q))

/// Other results.
let (|Unit0T1|_|) (p: int) : int -> unit option = id (fun n -> if n > p then Some() else None)
let (|Unit1T2|_|) (p: int) (q: int) : int -> unit option = id (fun n -> if n > p + q then Some() else None)
let (|Bool0T1|_|) (p: int) = id (fun (n: int) -> n > p)
let (|Function0T1|_|) (p: int) : int -> (int -> int) option = id (fun n -> Some(fun m -> n + m + p))

[<return: Struct>]
let (|Struct0T1|_|) (p: int) : int -> int voption = id (fun n -> ValueSome(n + p))

/// Other ways to write them.
let (|Short0T1|_|) (p: int) : One = id (fun n -> Some(n + p))
let (|Inferred0T2|_|) (p: int) = id (fun q (n: int) -> Some(n + p + q))
let (|Generic0T1|_|) (p: 'a) : int -> ('a * int) option = id (fun n -> Some(p, n))
let inline (|Inline0T1|_|) (p: int) = id (fun (n: int) -> Some(n + p))

[<CompiledName("Renamed")>]
let (|Renamed0T1|_|) (p: int) : int -> int option = id (fun n -> Some(n + p))

[<CompiledName("Shared")>]
let (|Shared0T1|_|) (p: int) : int -> int option = id (fun n -> Some(n + p))

[<CompiledName("Shared")>]
let shared (x: string) = x

/// Ones that a use of has an error, a result of no known type, or that are no
/// active patterns to F#.
[<System.Obsolete("gone", true)>]
let (|Gone0T1|_|) (p: int) : int -> int option = id (fun n -> Some(n + p))

let (|Unmade0T1|_|) (p: int) : int -> 'r option = id (fun _ -> None)
let ``|A-B|_|`` (p: int) : int -> int option = id (fun n -> Some(n + p))

/// Ones that always match.
let (|Total0T1|) (p: int) : int -> int = id (fun n -> n + p)
let (|Total1T1|) (p: int) (n: int) = n + p
let (|Even|Odd|) (n: int) = if n % 2 = 0 then Even n else Odd n
