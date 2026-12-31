namespace N
type Tensor() =
    member t.Shape = [| 1 |]
    member t.Get(b: int[,]) = 1
namespace N
[<AutoOpen>]
module SlicingExtensions =
  type Tensor with
    [<System.Obsolete>]
    /// <summary></summary>
    member t.GetSlice(i0min: int option, i0max: int option) =
        let i0given = if i0min.IsSome then 1 else 0
        let i0max = defaultArg i0max (t.Shape[0] - 1)
        t.Get(array2D [[i0max; i0given]])
    member t.Plain(a: int) =
        let b = a
        defaultArg (Some b) 0
