namespace L
type D = { X: int }
type E = { Y: int } with static member Parse (s: string) = { Y = s.Length }
[<AutoOpen>]
module Ext =
    type D with
        static member Parse (s: string) = { X = s.Length }
[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module D =
    let x (d: D) = d.X
[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module E =
    let y (d: E) = d.Y
type U = | P | Q of int
[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module U =
    let z (d: U) = d
type V = | P2 | Q2 of int
module Gen =
    let constant (x: int) = x
    let other (x: int) = x
type R = { Z: int } with
    static member internal Both (a: R, b: R) = a
[<assembly: System.Runtime.CompilerServices.InternalsVisibleTo("extlib")>]
do ()
namespace L2
type Result = { W: int } with
    static member internal Both (a: Result, b: Result) = a
    static member Pub (a: Result) = a
type internal Random () =
    static member Next2 (x: int) = x
