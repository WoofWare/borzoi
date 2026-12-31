/// The names that F# knows here are the ones in `Ren.New` under another name.
namespace Ren.Old

type Widget() =
    static member Prop = 4uy
    static member Alias = 4uy
    static member Both = 4uy

type BothRead() =
    static member A = 4uy
    static member B = 4uy
    static member Shared = 4uy

type Taken() =
    static member P = 4uy
    static member Q = 4uy

type Crowded() =
    static member Elsewhere = 4uy
    static member Beside = 4uy

type CrowdedHeir() =
    static member Elsewhere = 4uy

type Base() =
    member _.A = 4uy
    member _.B = 4uy
    member _.Reads = 4uy
    member _.Writes = 4uy

module Values =
    [<Literal>]
    let Lit = 4uy

    [<Literal>]
    let AliasLit = 4uy

    [<Literal>]
    let Dec = 4uy

    [<Literal>]
    let AliasDec = 4uy

module SharedLiterals =
    [<Literal>]
    let One = 4uy

    [<Literal>]
    let Two = 4uy

/// A property of a class, by how it is read and written.
namespace Ren.New

type Widget() =
    let mutable stored = 0

    [<CompiledName("Alias")>]
    static member Prop = "prop"

    [<CompiledName("BothAlias")>]
    static member Both
        with get () = 1.5
        and set (_: float) = ()

    [<CompiledName("InstanceAlias")>]
    member _.Instance = 'c'

    [<CompiledName("InstanceBothAlias")>]
    member _.InstanceBoth
        with get () = stored
        and set value = stored <- value

    /// F# compiles this to two properties, `AutoAlias` to read it and `Auto`
    /// to set it.
    [<CompiledName("AutoAlias")>]
    member val Auto = 1L with get, set

    member _.Split
        with [<CompiledName("SplitAlias")>] get () = 1u

    [<CompiledName("IndexedAlias")>]
    member _.Indexed
        with get (i: int) = string i

    [<CompiledName("WrittenAlias")>]
    member _.Written
        with set (_: int) = ()

    member _.Plain = "plain"

    [<CompiledName("MethodAlias")>]
    static member Method(x: int) = x

type Derived() =
    inherit Widget()

/// Each property compiles to the other's name.
type Swapped() =
    /// Alpha.
    [<CompiledName("Beta")>]
    static member Alpha = 1

    [<CompiledName("Alpha")>]
    static member Beta = "beta"

    [<CompiledName("Second")>]
    member _.First = 1

    [<CompiledName("First")>]
    member _.Second = "second"

/// The compiler gives a compiled name on an accessor to the property, even one
/// that looks like another's accessor. F# code can write the attribute that it
/// records an F# name in, which means nothing here.
type Accessors() =
    inherit Ren.Old.Base()

    member _.Lying
        with [<CompiledName("get_Reads")>] get () = 1

    member _.Claims
        with [<CompilationSourceName("get_Writes")>] get () = 2

    [<CompiledName("Alias")>]
    member _.Forged
        with [<CompilationSourceName("get_B")>] get () = "forged"

/// A method that has an accessor's name and isn't one.
type Methods() =
    inherit Ren.Old.Base()

    member _.get_A(x: string) = x
    member _.set_B(_: string) = ()

/// Two properties compile to one, which reads the first and sets the second.
type Merged() =
    [<CompiledName("Shared")>]
    member _.Reads = 1

    [<CompiledName("Shared")>]
    member _.Writes
        with set (_: string) = ()

/// As `Merged`, with the property that is set first in the source, and one that
/// no other assembly can use.
type MergedOther() =
    [<CompiledName("Shared")>]
    member _.Writes
        with set (_: string) = ()

    [<CompiledName("Shared")>]
    member _.Reads = 1

    [<CompiledName("Open")>]
    member private _.Hidden
        with set (_: int) = ()

    member _.Open = 1.5

/// Two properties compile to one, which has the type of the one that no other
/// assembly can use. A reference assembly doesn't have its accessor.
type Hiding() =
    [<CompiledName("Shared")>]
    member private _.Hidden
        with set (_: int) = ()

    [<CompiledName("Shared")>]
    member _.Reads = "reads"

/// As `Hiding`, over a property that isn't renamed.
type HidingPlain() =
    [<CompiledName("Open")>]
    member private _.Hidden
        with set (_: int) = ()

    member _.Open = 1.5

/// Two properties of one type compile to one, so that only the names of its
/// accessors tell.
type SameType() =
    [<CompiledName("Shared")>]
    member _.Reads = 1

    [<CompiledName("Shared")>]
    member _.Writes
        with set (_: int) = ()

/// The compiler gives a getter of `unit` nothing to return.
type Units() =
    [<CompiledName("NothingAlias")>]
    member _.Nothing = ()

    member _.Both
        with get () = ()
        and set (_: unit) = ()

/// Two properties compile to one, which can only have the getter of `A`.
type BothRead() =
    [<CompiledName("Shared")>]
    static member A = 1

    [<CompiledName("Shared")>]
    static member B = "b"

/// `Q` takes the compiled name of `P`, which isn't renamed.
type Taken() =
    [<CompiledName("P")>]
    static member Q = "q"

    static member P = 1

/// As `BothRead`, over a type that has the names too.
type Inheriting() =
    inherit Ren.Old.Base()

    [<CompiledName("Shared")>]
    member _.A = 1

    [<CompiledName("Shared")>]
    member _.B = "b"

    [<CompiledName("Alias")>]
    member _.Reads = 1

/// Two static getters compile to one property. The rest is what F# finds beside
/// them, some of it by a name that an accessor could have.
type Crowded() =
    [<CompiledName("One")>]
    static member First = 1

    [<CompiledName("One")>]
    static member Second = "second"

    static member get_Bar = 22
    static member Beside = 'b'
    static member Call(x: int) = x
    member _.Own = 1.5

    [<DefaultValue>]
    static val mutable private hidden: int

    static member val Stored = 1 with get, set

type CrowdedHeir() =
    inherit Crowded()

    static member OfHeir = "heir"

/// As `Crowded`, with a type parameter.
type CrowdedOf<'a>() =
    [<CompiledName("One")>]
    static member First = 1

    [<CompiledName("One")>]
    static member Second = "second"

    static member Beside = 'b'

type CrowdedOfHeir() =
    inherit CrowdedOf<int>()

/// The compiled type of a property that is a pointer isn't its accessors', with
/// nothing shared.
type Pointers(p: nativeptr<byte>) =
    member _.Pointer = p
    member _.Length = 1

    member _.Settable
        with get () = p
        and set (_: nativeptr<byte>) = ()

/// Two types that only the number of type parameters tells apart.
type Counted() =
    [<CompiledName("PropAlias")>]
    static member Prop = 1

type Counted<'a>() =
    [<CompiledName("OtherAlias")>]
    static member Prop = "generic"

    [<CompiledName("TupleAlias")>]
    static member StructTuple = struct (1, "two")

    [<CompiledName("LongAlias")>]
    static member LongTuple = (1, 2, 3, 4, 5, 6, 7, 8, 'n')

    [<CompiledName("SingleAlias")>]
    static member Single = System.Tuple<int> 1

type StaticAuto() =
    [<CompiledName("AutoAlias")>]
    static member val Auto = 1L with get, set

type Record =
    { Field: int }

    [<CompiledName("RecordAlias")>]
    member r.OfRecord = string r.Field

    [<CompiledName("RecordStaticAlias")>]
    static member StaticOfRecord = 1

type Union =
    | A
    | B

    [<CompiledName("UnionAlias")>]
    member _.OfUnion = "union"

    [<CompiledName("UnionStaticAlias")>]
    static member StaticOfUnion = 1

[<Struct>]
type Struct =
    val X: int

    [<CompiledName("StructAlias")>]
    member s.OfStruct = string s.X

    [<CompiledName("StructStaticAlias")>]
    static member StaticOfStruct = 1

type Events() =
    let changed = Event<System.EventHandler, System.EventArgs>()

    [<CLIEvent; CompiledName("ChangedAlias")>]
    member _.Changed = changed.Publish

module Values =
    [<Literal; CompiledName("AliasLit")>]
    let Lit = "lit"

    [<Literal; CompiledName("AliasDec")>]
    let Dec = 1.5M

    [<CompiledName("AliasValue")>]
    let value = 3

    [<Literal>]
    let Kept = 'k'

    [<Literal; CompiledName("AliasNull")>]
    let Null: string = null

/// Two literals compile to fields of one name.
module SharedLiterals =
    [<Literal; CompiledName("AliasShared")>]
    let One = 1

    [<Literal; CompiledName("AliasShared")>]
    let Two = "two"
