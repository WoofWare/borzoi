namespace Unsigned

module Opened =
    let inOpened = 1

    module Nested =
        let inNested = 1

    type NestedClass() = class end

type Union =
    | Case
    | OtherCase

#if OPENED
[<assembly: AutoOpen("Unsigned.Opened")>]
do ()
#endif
