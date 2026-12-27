namespace Lib

[<AutoOpen>]
module Auto =
    module Foo =
        let Bar = 1

    type Quux =
        | Quux of int

    let (|Within|_|) (limit: int) (x: int) = if x < limit then Some() else None

namespace System.Collections.Generic

module Mode =
    let On = 1

type Info() =
    class
    end
