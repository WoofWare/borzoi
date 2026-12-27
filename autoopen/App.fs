module App

let shared = 1
let other = 1

module Use =
    open AutoLib

    // Only the implementation says [<AutoOpen>], and F# reads the signature:
    // `Hidden` stays shut, and this is the file's own.
    let a: int = shared

    // Only the signature says it, and that opens `Shown`: the library's.
    let b: string = other
