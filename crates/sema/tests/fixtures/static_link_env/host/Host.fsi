namespace Linked

type HostPublic =
    | HostA
    | HostB of int

type HostPrivate =
    private
    | HostC
    | HostD of int

type HostHidden

type Shared<'a> =
    | HostShared of 'a

type SharedPrivate<'a> =
    private
    | HostSharedPrivate of 'a

type SharedHidden<'a>

type Both<'a> = | HostBoth of 'a

/// It is compiled as `BothModule`, beside the guest's `Both`.
[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module Both =
    type Inner =
        | HostInner

    type InnerPrivate =
        private
        | HostInnerPrivate

    type InnerHidden

    /// The compiler links in only a library that the source uses.
    val use': GuestPublic -> int
