module A
open System
open Microsoft.FSharp.Reflection
let isRecord (ty: Type) = FSharpType.IsRecord(ty, true)
let fields (ty: Type) = FSharpType.GetRecordFields(ty, true)
