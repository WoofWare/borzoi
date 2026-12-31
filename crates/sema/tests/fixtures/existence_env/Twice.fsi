/// F# lets a signature declare one value twice, and goes by the first of them.
module Existence.Twice

val internal hiddenThenPublic: int
val hiddenThenPublic: int
val publicThenHidden: int
val internal publicThenHidden: int
