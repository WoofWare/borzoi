namespace Ns

/// The values, the function and the active patterns, which `open Ns`
/// brings into scope through this module.
[<AutoOpen>]
module Vals =
    let limit = 20
    let twice (x: int) = x * 20
    let (|Even|_|) (x: int) = if x % 2 = 0 then Some() else None
    /// Parameterised: in `| Foo x -> ...` its `x` is an argument, not a binder.
    let (|Foo|_|) (d: int) (x: int) = if x = d then Some x else None
    /// Parameterised, and carrying no value: `let (Near x) = 3` is legal, and
    /// its `x` is an argument, not a binder.
    let (|Near|_|) (d: int) (x: int) = if x = d then Some () else None

type Widget() =
    static member Make() = 30

/// What `open type Ns.Statics` brings in.
type Statics =
    static member limit = 21
    static member twice(x: int) = x
    static member Make() = 31

module Helpers =
    let go = 10

type Shape =
    | Foo of int
    | Bar

exception Boom of int

module Shapes =
    type Sq() =
        static member Side = 2
