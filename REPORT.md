# pawprint-268: the 268 differences in `WoofWare.PawPrint.Test` are the harness's, not ours

There's no branch: this is reading only.

## What they are

Every listed difference has the same shape:

```
"TestAssemblyReadCache.fs":365..379 "DumpedAssembly" -> FCS in-proj decl Some("Assembly.fs"):701..701, we gave Entity(EntityHandle(25938))
```

The names are `DumpedAssembly`, `Assembly`, `Assembly.readFile`, `TypeResolutionResult` and its cases. All of them are declared in the referenced library `WoofWare.PawPrint.Domain`, in its `Assembly.fs` (`type DumpedAssembly` at line 67, `type TypeResolutionResult` at 357, `module Assembly` at 368). We bind them to that library's entities, as we should.

## Why the harness calls them differences

`resolve_real_project_diff` reads FCS's records with `parse_fcs_uses_project` (`crates/lsp/tests/all/common/mod.rs`, about line 806). It matches each declaration's file to the project's sources **by file name only** (`by_name`, `lookup`), and its comment says callers must give files distinct names. The test only checks that the *project's own* files have distinct names, not that no referenced library has a file of the same name.

`WoofWare.PawPrint.Test` has its own `Assembly.fs`, its first Compile item. So FCS's declaration in `…/WoofWare.PawPrint.Domain/Assembly.fs` is looked up as the test project's `Assembly.fs`:
- It is graded as an in-project declaration.
- Its position is converted against the wrong text. The test project's `Assembly.fs` is 23 lines and **701 bytes long**, so a declaration at Domain's line 67 or 357 clamps to its end: `701..701`.

The difference is between a misfiled FCS record and our correct one. It isn't a wrong answer of ours.

**How sure am I:**
- That the harness misfiles these: certain. The file sizes and the matching code show it.
- That our target is right: very likely, but not checked record by record. The log shows 40 of the 268, all with this shape. I haven't checked that the other 228 have it too, nor whether the 2 more with the assembly name (270) are of the same kind or friend internals.

## Is the CI gate affected?

No, as far as I can tell. The whole-project gate (`borzoi-corpus-diff`) reads FCS's records with its own `parse_project_uses`, which keys by full path: its doc says "the full paths identify which file each use belongs to". Only the hand-run `resolve_real_project_diff` matches by file name.

## A fix, if you want one (not done)

In `parse_fcs_uses_project`, match a declaration's file by full path, or fall back to a name match only when the full path isn't one of the sources' and no referenced file could share the name. The smallest sound change is to resolve the declaration file by full path, as `borzoi-corpus-diff` does, with the same symlink normalisation it uses.

Then `WoofWare.PawPrint.Test` would show only what's real. That's useful for `2502`'s measurement, because PawPrint's test project is a friend of its library.
