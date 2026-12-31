// Wrong answers 8, 9 and 10. Build Lib first; compile with --out:extlib.dll.
namespace T
module A =
    open System
    open L
    open L2
    let a = D.Parse "x"
    let b = U.P.ToString()
    let c = Gen.constant 1
    let d (x: L2.Result) = Result.Both (x, x)
    let e = Random.Next2 3
