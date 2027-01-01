# #1858 and #1862: an object expression's interfaces as F#'s grammar has them

**Parked until the quota resets on 6 January 2027. Please don't review this version.**

**Where it stands:** `8f17ff444` on `claude/interface-after-binding-1858`, on top of an old version of #2019's change (`00b5430`). It compiles, its
two grids, lint and the eight sweeps I ran passed, and I stopped its full `cst` tests before they finished. It fixes both issues by the same
rule, so there is no separate branch for #1862.

**Round 1's two findings are both about property accessors.** They're fixed on `claude/and-after-an-accessor`, straight on `main`, not here.

**What's left to do:**

1. Rebase onto #2019's final version (`claude/interface-right-of-new-2019`) and onto the accessor change, and take the accessor part out
   (`parse_get_set_clause`).
2. See whether the errors for a base that is more than a constructor call, and for members that an object can't have, can be a small change below
   this one. I haven't looked into that yet.
3. Run #2019's new `end` cells and the subagent's texts on it, which I haven't done. Then the usual checks and a new report.

## Issue text for the accepted loss

`ACCEPTED` in `parser_diff_obj_expr_layout_grid.rs` needs this issue's number.

> **cst: an unclosed object expression that ends in `interface I)` takes the next declaration into its `let`**
>
> F# rejects this text, and keeps both declarations, `v` and `after`:
>
> ```fsharp
> module M
> let v =
>     { new T() with
>         member _.M = 1
>           interface I)
> let after = 1
> ```
>
> With the change for #1858 and #1862, we read `let after` as the body of `let v`, so the module has an expression where `v`'s declaration
> should be. Both names are still in the tree. Before that change we kept `v`'s declaration, but `after` was only error tokens.
>
> The same `)` after a property with accessors is already read this way on `main`, so it's the general recovery from an unclosed brace and not
> something about interfaces.
>
> **Done when** `v` and `after` are both declarations of the module, and the entry is gone from `ACCEPTED` in
> `crates/cst/tests/all/parser_diff_obj_expr_layout_grid.rs`.
