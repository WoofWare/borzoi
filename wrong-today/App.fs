namespace App

type Foo =
    | Bar

type Quux =
    | Quux of string

module Use =
    open Lib

    // F# asks modules first: the library's `Foo.Bar`, an int.
    let a: int = Foo.Bar

    // The library's `Quux` is opened after the project's.
    let b: Lib.Auto.Quux = Quux 1

    // `limit` is the pattern's parameter, and so the function's argument.
    let c (limit: int) (x: int) =
        match x with
        | Within limit -> limit
        | _ -> 0
