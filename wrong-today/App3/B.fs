namespace App

open System.Collections.Generic

module Use =
    // The library's module, not the project's union case.
    let a: int = Mode.On

    // The library's class, opened over the project's record.
    let b (x: Info) = x.GetHashCode()

type Late =
    | On

module Late2 =
    // The type is newer than the `open`.
    let c = Late.On
