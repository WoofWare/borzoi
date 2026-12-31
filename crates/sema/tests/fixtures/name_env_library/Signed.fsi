/// What a signature says, which F# goes by, and not what the code does.
namespace Signed

/// The code has `[<AutoOpen>]`.
module OpenedInCode =
    val inOpenedInCode: int

[<AutoOpen>]
module Opened =
    val inOpened: int

/// The code has `[<RequireQualifiedAccess>]` on both.
type Union =
    | UnionCase
    | OtherCase

type Record = { RecordLabel: int }

/// In another order than in the code.
type Second<'a> = class end
type Second = class end

module Values =
    val second: int
    val first: int

namespace Signed.Hidden

type HiddenUnion
type HiddenRecord
type HiddenClass
