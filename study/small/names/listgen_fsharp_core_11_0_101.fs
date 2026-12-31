module A
open System.Collections.Generic
let f (acc: int list) = acc |> List.toArray
let g (n: int) : int[] = Array.zeroCreate n
open System
let h (n: int) : int[] = Array.zeroCreate n
