/// Types whose source names and compiled names fall on different sides of
/// FSharp.Core's.
namespace CoreNames.Lib

[<CompiledName("CustomText")>]
type String() =
    static member Custom = 1

[<CompiledName("Array")>]
type MyVec() =
    static member Bar = 1
