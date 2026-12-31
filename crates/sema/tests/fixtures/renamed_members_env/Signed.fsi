/// Renamed members that a signature file lists, beside ones that it hides.
namespace Ren.Signed

type Signed =
    new: unit -> Signed

    [<CompiledName("Alias")>]
    static member Prop: int

module Literals =
    [<Literal; CompiledName("AliasLit")>]
    val Lit: string = "signed"
