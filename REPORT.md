# 2114b facts: does F# bind `T.Name` to a C#-style extension; late `open` in `rec` scopes; what design A wins back

These are facts only; nothing here is built for real. The F# answers come from FCS through `tools/fcs-dump` (`uses-project-batch`), run against scratch libraries built on this machine (Linux, .NET 10 SDK from `nix develop`). Our answers come from the resolver and inference at `49e15dc` (the 2114b head) and at `main` + #1996, as noted against each.

The libraries and probes are in the session's scratch space, not on any branch:

- `FactsCs` (C#):
  - `Facts.Cs.Calc`, with own statics `Own(int)` and `Shared(int)`;
  - `CalcExt`, with C#-style extensions `Tail(this Calc, string)`, `Shared(this Calc, string)`, `Gen<T>(this Calc, T)` and `Prop(this Calc)`;
  - `Calc14`, with C# 14 `extension(Calc c) { IProp; IMeth(string) }` and `extension(Calc) { static SProp; static SMeth(string); static Own(string) }`.
- `FactsFs` (F#):
  - `Facts.Fs.Calc`, with the same own statics;
  - `[<Extension>] CalcExt`, with `Tail`, `Shared`, `Gen<'T>` and `Prop`, plus `FsTail` on the C# `Calc`;
  - `[<Extension>] Self`, whose `SelfTail(a : Self, s)` extends its own container;
  - for contrast, the F# optional extension `Facts.Fs.Opt.Opt`, which adds `static member OptTail(string)` to `Calc`.
- `FactsRec` (F#):
  - `Lib.Calc`, with `static member Tail(int)`;
  - `Lib.Ext`, whose `[<AutoOpen>] module E` holds `type Lib.Calc with static member Tail(s : string)`.

## 1. For A: does F# ever bind `T.Name`, or `T.Name` as a value, to a C#-style extension?

**No.** In every place tried, with the extension written in C# or in F#, `T.Name` never binds the extension. It either fails (FS39, "not defined") or binds `T`'s own static of that name (FS1 if the arguments don't fit). Only an instance call `c.Name …` or a call through the container `CalcExt.Name(c, …)` reaches the extension.

| Probe (T = `Calc`; library in C# and in F#, same answers) | FCS |
|---|---|
| `Calc.Tail "abc"` (name only the extension has) | FS39 |
| `Calc.Tail (c, "abc")` (receiver first) | FS39 |
| `Calc.Tail` as a value | FS39 |
| `Calc.Gen 1` (generic extension) | FS39 |
| `Calc.Prop`, `Calc.Prop ()` (property-like `Prop(this Calc)`) | FS39 |
| `Calc.Shared "abc"`, `Calc.Shared (c, "abc")` (name also T's own static) | binds own `Calc.Shared(int)`, FS1 |
| `Facts.Cs.Calc.FsTail "abc"` and `(Calc(), "abc")` (F#-written extension of a C# type) | FS39 |
| `c.Tail "abc"` | binds `CalcExt.Tail` |
| `CalcExt.Tail (c, "abc")` | binds `CalcExt.Tail` |
| **T is the container:** `Self.SelfTail (s, "abc")` | binds `Self.SelfTail`, but as `Self`'s own static method, which it also is, not as an extension |
| `Self.SelfTail "abc"` | binds the same own static, FS1 (it wants `Self * string`) |
| `s.SelfTail "abc"` | binds (instance use of the extension) |
| C# 14: `Calc.SProp`, `Calc.SMeth "x"` (static extension members) | FS39: F# does not see C# 14 static extension members |
| C# 14: `Calc.Own "x"` (static extension shares an own static's name) | binds own `Calc.Own(int)`, FS1 |
| C# 14: `c.IProp` | FS39 |
| C# 14: `c.IMeth "x"` | binds `Calc14.IMeth` (it compiles to a plain C#-style extension method) |
| C# 14: `Calc.IMeth "x"` | FS39 |
| Same file: `[<Extension>]` members of a `[<Extension>]` type, also inside an `[<AutoOpen>]` module: `Calc.Tail "abc"`, `Calc.ITail "abc"`, `Calc.Tail "x"` after `open type CalcExt` | FS39 |
| Same file: `Calc.Own "abc"` where an `[<Extension>]` `Own(Calc, string)` exists | binds own `Calc.Own(int)`, FS1 |
| Same file: `open type CalcExt; Tail (c, "x")` | FS39 ("value or constructor not defined") |
| For contrast, an F# optional extension: `Calc.OptTail "abc"` after `open Facts.Fs.Opt` | binds `Facts.Fs.Opt.Opt.OptTail` |

The checked-in `static_overload_grid` agrees: its `cs`, `cs14`, `fse` and `self` `("abc")` calls give FCS's own-type binding with an error.

The `Self` row is the one place a C#-style extension's *method* is bound by `T.Name`. There, T is the container, and the method is bound as T's ordinary static, which F# already reaches through T's own member table. Recording C#-style extensions as instance-only doesn't change that: the member table still has it.

## 2. For B: `module rec` with an `open` after the use

Each probe below is one whole file:

- **R0** (not `rec`): `module R0`, `let r = Lib.Calc.Tail "abc"`, `open Lib.Ext`, then `let after = Lib.Calc.Tail "abc"`.
- **R1**: `module rec R1`, `let r = Lib.Calc.Tail "abc"`, `open Lib.Ext`.
- **R2**: `namespace rec R2`, a `module M` holding `let r = Lib.Calc.Tail "abc"`, then `open Lib.Ext`.
- **R3**: `module rec R3`, a nested `module Inner` holding `let r = Lib.Calc.Tail "abc"`, then `open Lib.Ext` inside `Inner`.
- **R4**: `module rec R4`, `let r = Lib.Calc.Tail 1` (the own static's argument type), `open Lib.Ext`.

In the table, "line 2" (or line 3) is the `Lib.Calc.Tail` before the `open`; R0's line 4 is the one after it.

| Probe | FCS diagnostics | FCS binds | 2114b (`49e15dc`) | `main` + #1996 |
|---|---|---|---|---|
| R0 line 2 | FS1 | own `Lib.Calc.Tail` | `Member Calc.Tail` (own): right | `Member Calc.Tail`: right |
| R0 line 4 | none | **extension** `Lib.Ext.E.Tail` | `Deferred(QualifiedAccess)` | `Member Calc.Tail` (own): **wrong** |
| R1 line 2 | **FS3200, Error severity** ("open declarations must come first") | **extension** `Lib.Ext.E.Tail` | `Member Calc.Tail` (own): **wrong** | **wrong** |
| R2 line 3 | FS3200 | extension `E.Tail` | **wrong** | **wrong** |
| R3 line 3 | FS3200 | extension `E.Tail` | **wrong** | **wrong** |
| R4 line 2 | FS3200 | own `Lib.Calc.Tail` (its argument fits) | `Member Calc.Tail`: right | right |

**So the hypothesis holds.** Despite FS3200, which is an error, FCS applies a `rec` scope's later `open` to the uses before it and binds the extension. We commit to `Calc.Tail` in R1, R2 and R3, on 2114b and on `main` alike, so this wrong answer predates 2114b.

Inference (`infer_file`'s member resolution at the `Tail` leaf) answers `None` in every row.

### It isn't about extensions

A late `open` in a `rec` scope reaches ordinary names too. R5 is `module rec R5`, `let r = Console.Out`, `let s = Lib.Calc.Tail 1`, `open System`. FCS binds `System.Console.Out` on line 2, through the `open` on line 4, with FS3200. We answer `Deferred(UnboundName)` for `Console`, which is safe, because no `open` placed earlier gives `Console` another meaning.

The wrong answers come where an earlier-placed meaning exists for the late `open` to shadow, as in R1–R3. So the fault is that the resolver reads `open` by position inside `rec` scopes, and extensions are one way it shows. A fix through B (asking `ExtensionScope` once after the walk) would cover the extension cases only if that scope is computed for the whole `rec` group, not up to the use. A `module rec` whose late `open` brings a module or type that should shadow an earlier commit has the same fault, and B alone would not fix it. I did not build such a probe.

## 3. What A would win back, by count

The scratch build is branch-free, on `49e15dc`. It records C#-style extensions as instance-only:
- `crates/assembly/src/existence.rs`: both rows' `instance: None` become `Some(true)`;
- `crates/sema/src/resolve/extension_names.rs`: `names.add(&name, true, true)` becomes `(true, false)`.

Each count below is the run under A against the same run at `49e15dc`, both on this machine.

| Measure | 2114b | under A | Moved |
|---|---|---|---|
| Project corpus: matches | 18489 project, 8244 assembly | 18489 project, **8245** assembly | +1: `WoofWare.PawPrint.Domain` `Assembly.fs:670:19-46 "GetRowNumber"` goes from `assembly-deferral qualified-access assembly_type_member` to `assembly-match member` |
| Project corpus: divergences, handler probes | 0, 0 | 0, 0 | none |
| resolve-diff | 22895 match, 0 diverge, 5 alt-binder; assembly targets 12843 of 16355 | the same | none |
| infer-diff | 621 expressions + 931 binders agree, 0 diverge | the same | none |
| infer-corpus-dump (ungraded) | — | 37 files' hashes move | +16 commits alone, +14 in directories, over 12 files; no file loses one |
| `static_overload_grid` | — | 6 lines | `cs out ("abc")` and `cs out (1)` go from declining to committing in both resolve and infer; `fse` and `self` `out ("abc")`/`(1)` go from infer declining to committing. Every one agrees with FCS. |
| Other sema integration tests and sema sweeps | pass | pass | none |

Under A, one more test fails: `static_overload_grid::every_pickled_member_extension_names_its_type_def` ("the fixture declares `Pfse` and `Pgen`'s members: []"). It is a check on the shape of the pickle's extension rows, which the scratch patch rewrote. It isn't an answer, and a real A would rewrite it.

**So by count, A wins back:**
- 1 commit in the project corpus;
- 0 in the resolve-diff and infer-diff samples;
- 6 in the grid;
- about 16 ungraded inference commits in the FCS-source dump.

Every graded one agrees with FCS. I didn't run A against the LSP's tests (`cargo test -p borzoi`) or `corpus-sweeps.sh lsp`.

## Commands

- Libraries: `nix develop --command bash -c 'cd <lib> && dotnet build -c Release'` for each of the three.
- FCS: `dotnet tools/fcs-dump/bin/Release/net10.0/fcs-dump.dll uses-project-batch`, with one JSON line `{paths, refs}` on stdin, for `PCs.fs`, `PFs.fs`, `PSame.fs` and `R0`–`R5.fs`.
- Ours on R0–R5: a scratch integration group, `facts_2114b::rec_probes`, which runs `resolve_file` and `infer_file` on each probe against System.Runtime, FSharp.Core and `FactsRec.dll`. I ran it with A applied, without A (the same answers), and on `main` + #1996.
- Under A: `cargo test -p borzoi-sema --test all` (1925 passed, the 2 above failed), `bash tools/ci/corpus-sweeps.sh sema` (only `infer-corpus-dump` moved), and `bash tools/ci/project-corpus-gate.sh` (only `resolution` moved, by the one line above). Everything ran in `nix develop`, with tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

## Not checked

- macOS.
- A against the LSP crate's tests and sweeps.
- A `rec` probe in which a late `open` brings a module or type that shadows an earlier commit, as opposed to an extension.
- C#-style extensions on generic or interface receivers, and extensions brought in through `open type`, other than the same-file row above.
