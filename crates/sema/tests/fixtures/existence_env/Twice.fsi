/// F# lets a signature declare one value twice. A path into the module finds the
/// first of them, and an `open` of the module brings both.
module Existence.Twice

val internal hiddenThenPublic: int
val hiddenThenPublic: int
val publicThenHidden: int
val internal publicThenHidden: int
