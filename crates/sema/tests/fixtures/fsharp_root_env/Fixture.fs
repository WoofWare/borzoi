namespace FSharp.Control

/// Shares its name with FSharp.Core's `Microsoft.FSharp.Control.Async`.
type Async = { FromRootAsync : int }

type RootOnly = { RootField : int }

/// Shares its name with a library's `Microsoft.FSharp.Control.Helpers`,
/// which `open FSharp.Control` doesn't reach.
module Helpers =
    let value = 1

namespace Microsoft.Extra

type Extra = { ExtraField : int }

namespace Shadow

/// Shares its name with FSharp.Core's `Microsoft.FSharp.Linq.QueryBuilder`,
/// which a later `open FSharp.Linq` brings back.
type QueryBuilder = { ShadowField : int }

/// A class another library also declares under `Microsoft.FSharp.Control`,
/// which `open FSharp.Control` doesn't reach.
type Lender() =
    member _.Shadow = 1
