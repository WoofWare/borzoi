/// Functions that share a compiled name with ones that the signature hides.
module Lost.Signed

/// Documented, beside hidden functions of its compiled name.
[<CompiledName("Hid")>]
val seen: int64 -> string

[<CompiledName("Pick")>]
val firstPick: int -> int

[<CompiledName("Pick")>]
val lastPick: string -> string
