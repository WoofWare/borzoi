namespace Ren.Signed

type Signed() =
    [<CompiledName("Alias")>]
    static member Prop = 1

    [<CompiledName("HiddenAlias")>]
    static member HiddenProp = "hidden"

module Literals =
    [<Literal; CompiledName("AliasLit")>]
    let Lit = "signed"

    [<Literal; CompiledName("AliasHidden")>]
    let Hidden = 1
