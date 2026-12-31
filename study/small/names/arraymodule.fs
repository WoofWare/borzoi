namespace N
[<AutoOpen>]
module Helpers =
    module Array =
        let twice (a: int array) = Array.append a a
namespace N
open System
module M =
    let g (a: int array) = Array.twice a
