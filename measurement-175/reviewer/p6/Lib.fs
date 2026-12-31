namespace Lib
module Util =
    let a = 1
type private Secret = { A : int }
type internal Semi = { S : int }
[<assembly: System.Runtime.CompilerServices.InternalsVisibleTo("App")>]
do ()
