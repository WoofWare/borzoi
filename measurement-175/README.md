# The measurements behind `docs/cross-project-references-plan.md` (#175)

Throwaway code. Paths in the scripts are the session's own, so they need changing before a rerun.

- `xproj.rs`: put it in `crates/corpus-diff/examples/` on `9dddaa8f7`. `measure ROOT TARGET` times the search and the memory, `fcs OUT TARGET DEPENDENT...` compares our answers and keys with F#'s, `names` lists the target's outside names and the words that we don't settle, `members DLL` prints the places the assembly reader keeps, and `dll` times reading one.
- For the F# compiler's projects, `DecidedSymbols::decides` in `crates/lsp/src/workspace.rs` was changed to return `true` (behind `XPROJ_ASSUME`), since the project files state every symbol.
- `xuses/`: asks F# for each library symbol's uses in another project, from source and through the DLL, and compares the key with it. `probe/` and `probe2/` are its inputs.
- `scripts/flat.py` writes the plain project files, from the compiler arguments that `dump_args.sh` and `dump2.sh` get from MSBuild. `sym.py` and `sieve.py` make the tables.
- `logs/`: what the runs printed.

The F# compiler's solution had these changes before it was built: released versions in place of preview packages, no MIBC packages, and a stub for one test package that isn't on nuget.org. `Directory.Build.props` also lost its Ppc64le condition.
- `reviewer/`: the probes of the reviewer who attacked the design. `x/` runs them.
