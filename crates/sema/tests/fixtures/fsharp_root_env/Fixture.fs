namespace FSharp.Control

/// Shares its name with FSharp.Core's `Microsoft.FSharp.Control.Async`.
type Async = { FromRootAsync : int }

type RootOnly = { RootField : int }

namespace Microsoft.Extra

type Extra = { ExtraField : int }

namespace Microsoft.FSharp.Linq

/// Shares its name with FSharp.Core's `Microsoft.FSharp.Linq.QueryBuilder`,
/// but `open FSharp.Linq` doesn't reach it: that reaches FSharp.Core's part
/// only.
type QueryBuilder = { LinqField : int }

namespace Shadow

/// Shares its name with FSharp.Core's `Microsoft.FSharp.Linq.QueryBuilder`,
/// which a later `open FSharp.Linq` brings back.
type QueryBuilder = { ShadowField : int }
