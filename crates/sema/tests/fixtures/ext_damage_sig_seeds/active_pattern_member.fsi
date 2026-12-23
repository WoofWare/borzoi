module A
type System.Int32 with
    member Third: i: int -> int64
type System.String with
    member (|Big|_|): x: int -> int64 option
val mid: int
