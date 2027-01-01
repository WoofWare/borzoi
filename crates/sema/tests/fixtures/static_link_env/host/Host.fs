namespace Linked

type HostPublic =
    | HostA
    | HostB of int

type HostPrivate =
    private
    | HostC
    | HostD of int

type HostHidden =
    | HostE
    | HostF of int

type Shared<'a> = | HostShared of 'a

type SharedPrivate<'a> = private | HostSharedPrivate of 'a

type SharedHidden<'a> = | HostSharedHidden of 'a

type Both<'a> = | HostBoth of 'a

[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module Both =
    type Inner = | HostInner

    type InnerPrivate = private | HostInnerPrivate

    type InnerHidden = | HostInnerHidden

    let use' guest =
        match guest with
        | GuestA -> 0
        | GuestB n -> n
