# Report for #704 (preliminary: some checks are still running)

Commit (not pushed yet): `a239e0a62e81d72f280e6014c2f4d3af4104d96f`

**A wrong type was found.** No fix has been tried. The port publishes types FCS
does not give on some programs FCS rejects, where `main` publishes nothing:

```fsharp
let f p (b: bool) =
    (if b then (1, (p; 2)))
    p
```

FCS: `'a -> bool -> 'a`. The port: `unit -> bool -> unit`. `main`: nothing.

The cause is already in `main`, which is wrong today on the same shape with an
argument check, where `mono: bool -> int`:

```fsharp
let f p (b: bool) =
    (if b then (1, mono p))
    p
```

FCS: `'a -> bool -> 'a`. `main` and the port: `bool -> bool -> bool`.

Details and the rest of the report follow when the checks finish.
