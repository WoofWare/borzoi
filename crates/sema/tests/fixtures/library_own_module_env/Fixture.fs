namespace App

module List =
    let map (f: int -> int) (xs: int list) = "App"

namespace Lib2

[<AutoOpen>]
module Opened =
    module Seq =
        let length (xs: seq<int>) = "Lib2"

module AssemblyAttributes =
    [<assembly: AutoOpen("Lib2")>]
    do ()

namespace Lib3

[<AutoOpen>]
module Opened3 =
    module Option =
        let get (x: int option) = "Lib3"
