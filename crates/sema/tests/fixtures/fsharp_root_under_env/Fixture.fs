namespace Microsoft.FSharp.Linq

/// Shares its name with FSharp.Core's `Microsoft.FSharp.Linq.QueryBuilder`,
/// but `open FSharp.Linq` doesn't reach it: that reaches FSharp.Core's part
/// only.
type QueryBuilder = { LinqField : int }

namespace Microsoft.FSharp.Control

/// Shares its name with the root `FSharp.Control.RootOnly`, which
/// `open FSharp.Control` reaches; this one it doesn't.
type RootOnly = { UnderField : int }

module Helpers =
    let value = 2

/// Shares its name with the fixture's `Shadow.QueryBuilder`, which an
/// earlier `open Shadow` brings and `open FSharp.Control` leaves.
type QueryBuilder = { UnderQuery : int }

/// A class of the same name as the fixture's `Shadow.Lender`.
type Lender() =
    member _.Under = 1
