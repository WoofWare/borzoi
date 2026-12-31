namespace Some.Project

type RemoveOptionsAttribute () =
    inherit System.Attribute ()

[<RemoveOptions>]
type Settings =
    {
        /// How often to try.
        Retries : int option
        Name : string
        Weights : Map<string, float * int[]> option
        Tags : string list
    }

    static member DefaultRetries () = 3
    static member DefaultWeights () = Map.empty

[<RemoveOptions>]
type Empty = { Only : bool }
