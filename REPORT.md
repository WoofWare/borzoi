# Four older wrong answers, found beside #2197

No branch. None of them involves a renamed member. I ran each program below on `main` at
`d722e3827`, against F#'s own answer for the same DLL, and F# reports no error in any.

## 1. A generic type hides an older one that isn't generic

```fsharp
// library
namespace Old
type Dup() =
    static member Beside = 4uy
namespace New
type Dup<'a>() =
    static member Beside = 'c'
```
```fsharp
module Use
open Old
open New
let a () = Dup.Beside
```

| | F# | borzoi |
|---|---|---|
| `Dup` | `Old.Dup` | `New.Dup` |
| `Dup.Beside` | `Old.Dup.Beside`, a `byte` | `New.Dup.Beside`, a `char` |

This is the worst of the four: the member itself is wrong, and so is its type.

## 2. A type keeps the first name of a path whose member it lacks

```fsharp
// library
namespace Old
type T() =
    static member X = 1uy
namespace New
type T() =
    inherit System.Collections.Generic.List<int>()
```
```fsharp
module Use
open Old
open New
let a () = T.X
```

| | F# | borzoi |
|---|---|---|
| `T` | `Old.T` | `New.T` |
| `T.X` | `Old.T.X` | no answer |

The same happens where the newer type is an interface: `New.I` with only
`abstract Me: int`, `Old.I` a class with a static `X`, and `I.X`.

`static_lookup` answers `Uncertain` for `X`, and the walk over the path
(`crates/sema/src/resolve/assembly.rs`, the `StaticLookup::Uncertain` arm) then declines
`X` but keeps `T`. My #2197 branch declines the whole path there, but only for a type whose
members are withheld. Doing it for every `Uncertain` should close this one. I haven't
tried it, and it would cost the type's name wherever the member is only overloaded.

## 3. `open type` puts a type's operator before the file's own

```fsharp
// library
namespace Lib
type Cmp() =
    static member (+.) (a: int, b: int) = 'c'
```
```fsharp
module Use
let (+.) a b = a + b + 1
open type Lib.Cmp
let a () = 1 +. 2
```

| | F# | borzoi |
|---|---|---|
| `+.` on the last line | the file's own, line 2 | `Lib.Cmp.op_PlusDot` |

It looks as if `open type` doesn't bring a static operator into scope by its symbol at
all. Without line 2, F# rejects the last line (FS0043, "The type 'int' does not support the
operator '+.'"), and borzoi still answers `Lib.Cmp.op_PlusDot`.

## 4. A property of type `nativeptr<byte>` is a `nativeint`

```fsharp
// library
namespace Lib
type P(p: nativeptr<byte>) =
    member _.Pointer = p
```
```fsharp
module Use
open Lib
let a (x: P) = x.Pointer
```

| | F# | borzoi |
|---|---|---|
| the type of `x.Pointer` | `nativeptr<byte>` | `System.IntPtr` |
| so, the type of `a` | `P -> nativeptr<byte>` | `P -> System.IntPtr` |

The compiler writes the property's own type as a native integer, and its getter's as a
pointer, so the reader could see it from the getter. The property needn't be renamed, so
this is the older form of what Codex found in round 5 of #2197. I tried `byte` only here.
From the reviewer's libraries, a property of `nativeptr<'T>` doesn't have the two types.
