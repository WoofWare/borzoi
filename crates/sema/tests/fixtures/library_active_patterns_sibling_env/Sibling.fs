/// `LibraryActivePatterns` opens this namespace for everyone, and has something
/// in it. F# opens only that library's part, so nobody sees this pattern
/// without an `open`.
namespace Helpers

[<AutoOpen>]
module Patterns =
    let (|OnlySibling|_|) (p: int) (n: int) = if n > p then Some n else None
