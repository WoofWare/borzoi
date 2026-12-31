namespace Linked

type GuestPublic =
    | GuestA
    | GuestB of int

type GuestPrivate =
    private
    | GuestC
    | GuestD of int

type GuestHidden =
    | GuestE
    | GuestF of int

type Shared = | GuestShared

type SharedPrivate = private | GuestSharedPrivate

type SharedHidden = | GuestSharedHidden

module Both =
    type Inner = | GuestInner

    type InnerPrivate = private | GuestInnerPrivate

    type InnerHidden = | GuestInnerHidden

    let one = 1

[<AutoOpen>]
module Silent =
    let shown = 1
