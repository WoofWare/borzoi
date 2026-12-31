// Fixture for the F#-kind property candidates `project_fsharp_members` keeps
// on records, exceptions and unions: `[<CompiledName>]` renames an IL
// *property* but not its accessors, so two renamed properties can trade IL
// names, and two can share one. Not diffed against fcs-dump, whose `entities`
// spells a property by its F# name alone.
namespace RenamedMembersNs

/// A record whose member properties trade IL names, beside a plain one.
type Swapped =
    { V: int }

    /// Compiled as the IL property `Second`, with accessor `get_First`.
    [<CompiledName("Second")>]
    member r.First = r.V

    /// Compiled as the IL property `First`, with accessor `get_Second`.
    [<CompiledName("First")>]
    member r.Second = string r.V

    /// Not renamed.
    member r.Plain = r.V + 1

    /// Compiled as the IL property `Drain`, with accessor `set_Sink` and no
    /// getter: only the setter names it otherwise.
    [<CompiledName("Drain")>]
    member r.Sink
        with set (_: int) = ()

    /// Not renamed, with a getter and a setter that both name it.
    member r.Both
        with get () = r.V
        and set (_: int) = ()

    /// Not renamed, with a setter and no getter.
    member r.Sunk
        with set (_: int) = ()

    /// Compiled as the IL property `Moved`, with accessors `get_Stay` and
    /// `set_Stay`: both name another.
    [<CompiledName("Moved")>]
    member r.Stay
        with get () = r.V
        and set (_: int) = ()

/// A record some of whose member properties share an IL property.
type Sharing =
    { V: int }

    member r.Beside = r.V

    /// Not renamed: the getter `get_Mixed` of the IL property `Mixed`.
    member r.Mixed = r.V

    /// Compiled into the IL property `Mixed` beside `Mixed`'s own getter, so
    /// that property's getter (`get_Mixed`) names it and its setter
    /// (`set_Other`) names another.
    [<CompiledName("Mixed")>]
    member r.Other
        with set (_: int) = ()

    /// Compiled into the IL property `Flipped` beside `Flipped`'s own setter,
    /// so that property's setter (`set_Flipped`) names it and its getter
    /// (`get_Flop`) names another.
    [<CompiledName("Flipped")>]
    member r.Flop = r.V

    /// Not renamed: the setter `set_Flipped` of the IL property `Flipped`.
    member r.Flipped
        with set (_: int) = ()

/// A class two of whose properties share an IL property.
type SharingClass(v: int) =
    new() = SharingClass 1

    [<CompiledName("Shared")>]
    member _.Read = v

    [<CompiledName("Shared")>]
    member _.AlsoRead = string v

    member _.Beside(x: int) = x

/// A union with a renamed member property.
type Coin =
    | Heads
    | Tails

    /// Compiled as the IL property `Other`.
    [<CompiledName("Other")>]
    member c.Renamed = 1
