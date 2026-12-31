namespace Microsoft.FSharp.Linq

/// Shares its name with FSharp.Core's `Microsoft.FSharp.Linq.QueryBuilder`,
/// but `open FSharp.Linq` doesn't reach it: that reaches FSharp.Core's part
/// only.
type QueryBuilder = { LinqField : int }
