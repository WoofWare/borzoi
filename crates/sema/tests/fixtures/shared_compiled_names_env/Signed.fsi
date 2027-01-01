/// Functions that share a compiled name with ones that the signature hides.
module Lost.Signed

/// Documented, beside hidden functions of its compiled name.
[<CompiledName("Hid")>]
val seen: int64 -> string

/// Documented, beside a hidden function and another of its compiled name.
[<CompiledName("Pick")>]
val firstPick: int -> int

/// Documented too.
[<CompiledName("Pick")>]
val lastPick: string -> string

/// A hidden extension member records this name for its method.
val Foo: string -> int64 -> string
