module A
open System.Collections.Generic
let last1 (x: IList<int>) = Seq.tryLast x
let last2 (x: List<int>) = Seq.tryLast x
type T() =
    member _.Args : IList<int> = failwith ""
let last3 (t: T) = Seq.tryLast t.Args
let last5 (e: System.AggregateException) = Seq.tryLast e.InnerExceptions
let last6 (e: System.AggregateException) = Seq.toList e.InnerExceptions
let last7 (e: string) = Seq.tryLast (e.ToCharArray())
let u = last1, last2, last3, last5, last6, last7
