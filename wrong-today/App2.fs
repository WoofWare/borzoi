namespace App

open System.Collections.Generic

[<RequireQualifiedAccess>]
type Mode =
    | On

type Info = { Name: string }

module Use =
    // The module is older than the type, and F# asks modules first.
    let a: int = Mode.On

    let b (x: Info) = x.Name

    open System.Collections.Generic

    // Opened again, so the library's `Info` is the newer.
    let c (x: Info) = x.GetHashCode()
