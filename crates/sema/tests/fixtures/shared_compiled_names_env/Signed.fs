module Lost.Signed

open System.Runtime.CompilerServices

// The compiler leaves out a function that the signature hides once nothing
// calls it, so each hidden one is kept from being inlined and is called.

[<CompiledName("Hid"); MethodImpl(MethodImplOptions.NoInlining)>]
let hidden (a: int) = string a

[<CompiledName("Hid"); MethodImpl(MethodImplOptions.NoInlining)>]
let alsoHidden (a: string) = a + "."

/// Documented, beside hidden functions of its compiled name.
[<CompiledName("Hid")>]
let seen (a: int64) = hidden (int a) + alsoHidden "" + string a

[<CompiledName("Pick"); MethodImpl(MethodImplOptions.NoInlining)>]
let middlePick (a: bool) = not a

[<CompiledName("Pick")>]
let lastPick (a: string) = if middlePick true then a else a + "."

[<CompiledName("Pick")>]
let firstPick (a: int) = a

type System.String with

    [<CompiledName("Foo"); MethodImpl(MethodImplOptions.NoInlining)>]
    member s.Foo(n: int) = s.Length + n

let Foo (s: string) (n: int64) = s + string (s.Foo 1) + string n
