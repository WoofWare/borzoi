module A
type Level = | Warn | Error
module M =
    open FSharp.Core
    let f (x: Result<int, string>) : Result<int, string> =
        match x with
        | Ok y -> Ok y
        | Error e -> Error e
