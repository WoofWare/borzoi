module A
type I<'K> =
    abstract One : 'K -> int
    abstract Lst : 'K list -> int
    abstract Two : 'K * 'K -> int
    abstract Ret : unit -> 'K
type A1<'K>() =
    member _.One(a: 'K) = 0
    interface I<'K> with
        member _.One(a: 'K) = 0
        member _.Lst(a: 'K list) = 0
        member _.Two(a: 'K, b: 'K) = 0
        member _.Ret() : 'K = failwith ""
type A2<'K>() =
    interface I<'K> with
        member _.One a = 0
        member _.Lst a = (let b : 'K list = a in 0)
        member _.Two(a, b) = (let c : 'K = a in 0)
        member _.Ret() = Unchecked.defaultof<'K>
[<AbstractClass>]
type B<'K>() =
    abstract One : 'K -> int
type A3<'K>() =
    inherit B<'K>()
    override _.One(a: 'K) = 0
type A4<'K> =
    | X of 'K
    interface I<'K> with
        member _.One(a: 'K) = 0
        member _.Lst(a: 'K list) = 0
        member _.Two(a: 'K, b: 'K) = 0
        member _.Ret() : 'K = failwith ""
type A5<'K>() =
    interface System.IEquatable<'K> with
        member _.Equals(a: 'K) = false
