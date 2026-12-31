module Lib
#if FAST
let f () = 1
#else
let f () = 2
#endif
