namespace App

open System.Collections.Generic

type Mode =
    | On

module Use =
    // The module is older than the type, and F# asks modules first.
    let a: int = Mode.On
