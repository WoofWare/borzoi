module A
type System.Int32 with
    member s.Third(i: int) = 0L
type System.String with
    member s.(|Big|_|) (x: int) = Some 0L
let mid = 1
