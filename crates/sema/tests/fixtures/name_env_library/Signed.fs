namespace Signed

[<AutoOpen>]
module OpenedInCode =
    let inOpenedInCode = 1

[<AutoOpen>]
module Opened =
    let inOpened = 1

[<RequireQualifiedAccess>]
type Union =
    | UnionCase
    | OtherCase

[<RequireQualifiedAccess>]
type Record = { RecordLabel: int }

type Second = class end
type Second<'a> = class end

module Values =
    let first = 1
    let second = 2
    let onlyInCode = 3

namespace Signed.Hidden

type HiddenUnion = | HiddenCase
type HiddenRecord = { HiddenLabel: int }

[<Sealed>]
type HiddenClass() = class end
