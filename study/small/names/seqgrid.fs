module A
open System.Collections.Generic
type E = System.AggregateException
let g1 (e: E) = Seq.toList e.InnerExceptions
let g2 (e: E) = Seq.length e.InnerExceptions
let g3 (e: E) = Some e.InnerExceptions
let g4 (e: E) = Seq.head e.InnerExceptions
let g5 (e: E) = Seq.map id e.InnerExceptions
let g6 (e: E) = List.ofSeq e.InnerExceptions
let g7 (e: E) = e.InnerExceptions |> Seq.toList
let g9 (x: List<int>) = Seq.toList x
let h1 (a: System.Reflection.Assembly) = Seq.toList (a.GetTypes())
let h2 (x: System.Diagnostics.Process) = Seq.toList (Seq.cast<obj> x.Modules)
let h3 (x: System.Text.RegularExpressions.Match) = Seq.toList x.Groups
let h4 (x: System.Text.RegularExpressions.Match) = Seq.toList x.Groups.Keys
let h5 (d: Dictionary<int, string>) = Seq.toList d.Keys
let h6 (s: string) = Seq.toList s
let use1 = (g1, g2, g3, g4, g5, g6, g7), (g9, h1, h2, h3, h4, h5, h6)
