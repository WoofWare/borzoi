# Report for #704 (preliminary: some checks are still running)

Commit: `e6312fd409f7a09624dba3029452a9c48f1126c8`, pushed to `claude/statement-related-to-unit-704` before its checks had finished. Do not review it as final yet.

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
