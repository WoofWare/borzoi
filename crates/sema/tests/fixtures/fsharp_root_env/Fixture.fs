namespace FSharp.Control

/// Shares its name with FSharp.Core's `Microsoft.FSharp.Control.Async`.
type Async = { FromRootAsync : int }

type RootOnly = { RootField : int }

namespace Microsoft.Extra

type Extra = { ExtraField : int }

namespace Shadow

/// Shares its name with FSharp.Core's `Microsoft.FSharp.Linq.QueryBuilder`,
/// which a later `open FSharp.Linq` brings back.
type QueryBuilder = { ShadowField : int }
