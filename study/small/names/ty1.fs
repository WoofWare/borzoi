module A
open System.IO
let a1 (s: string) = s.Length
let a2 (s: string) = s.Trim()
let a3 (s: Stream) = s.CanRead
let a4 (s: Stream) = s.Flush()
let a5 (s: Stream) = s.ReadByte() + 1
let a6 (s: Stream) = s.CopyTo(s)
let a7 (s: FileStream) = s.Name
let a8 (s: FileStream) = s.CanRead
let a9 (s: string) = s.Length |> ignore
let b1 (s: string) = [ s.Length ]
let b2 (s: string) = task { return s.Length }
let b3 (s: string) = if s.Length > 1 then printfn "%d" s.Length
let b4 (s: string) = fun () -> s.Length
let b5 (s: string) = try s.Length with _ -> 0
let b6 (s: string) =
    let n = s.Length
    n + 1
let b7 (s: string) = Some s.Length
let b8 (s: string) = { new System.IDisposable with member _.Dispose() = ignore s.Length }
type R = { N : int }
let c1 (r: R) = r.N
let c2 (r: R) = [ r.N ]
type C() =
    member _.M(s: string) = s.Length
    member _.P(r: R) = r.N
    member this.Q(s: string) = task { let! x = this.Q s in return s.Length }
