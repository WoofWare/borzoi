module Lost.Signed

open System.ComponentModel
open System.Runtime.CompilerServices

// The compiler leaves out a function that the signature hides once nothing
// calls it, so each hidden one is kept from being inlined and is called.

[<CompiledName("Hid"); MethodImpl(MethodImplOptions.NoInlining)>]
[<Description("hidden")>]
let hidden (a: int) = string a

[<CompiledName("Hid"); MethodImpl(MethodImplOptions.NoInlining)>]
[<Description("alsoHidden")>]
let alsoHidden (a: string) = a + "."

/// Documented, beside hidden functions of its compiled name.
[<CompiledName("Hid")>]
[<Description("seen")>]
let seen (a: int64) = hidden (int a) + alsoHidden "" + string a

[<CompiledName("Pick"); MethodImpl(MethodImplOptions.NoInlining)>]
[<Description("middlePick")>]
let middlePick (a: bool) = not a

[<CompiledName("Pick")>]
[<Description("lastPick")>]
let lastPick (a: string) = if middlePick true then a else a + "."

[<CompiledName("Pick")>]
[<Description("firstPick")>]
let firstPick (a: int) = a

type System.String with

    [<CompiledName("Foo"); MethodImpl(MethodImplOptions.NoInlining)>]
    [<Description("member Foo")>]
    member s.Foo(n: int) = s.Length + n

[<Description("Foo")>]
let Foo (s: string) (n: int64) = s + string (s.Foo 1) + string n
