namespace Linked

type GuestPublic =
    | GuestA
    | GuestB of int

type GuestPrivate =
    private
    | GuestC
    | GuestD of int

type GuestHidden

/// The host has types of these names at another arity.
type Shared =
    | GuestShared

type SharedPrivate =
    private
    | GuestSharedPrivate

type SharedHidden

/// The host has modules of these names, one of them beside a type.
module Both =
    type Inner =
        | GuestInner

    type InnerPrivate =
        private
        | GuestInnerPrivate

    type InnerHidden

    val one: int

/// Only the `.fs` file marks it `[<AutoOpen>]`, so F# doesn't open it.
module Silent =
    val shown: int
