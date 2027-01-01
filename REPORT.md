# #2292: `[<AutoOpen>]` and `[<RequireQualifiedAccess>]` from a library's signature

Branch `claude/signature-attributes-2292`, commit `4004fb4292daeb1fdb8c4f9508f703cf356a3605`, on `main` at `780c3559c`.

It no longer needs #2104. Only its checks did, so it carries its own copy of the library with another one linked in, and of
the pairing with F#'s declarations.

## What it does

F# decides both attributes from the library's signature data. We read them from the IL. The IL has the attributes of the
`.fsi` and the `.fs` together, so an attribute that only the `.fs` file writes was read as if it counted.

- Every declaration that the reader can match to its signature data takes both attributes from there. That includes the
  library's own declarations when another library is linked into it (`--staticlink`).
- Only FSharp.Core's own attributes count, as in F#. A library's class with the same full name is ignored.
- Exceptions get both attributes too. The compiler never writes an exception's attributes in the IL.

What it doesn't cover: a library whose signature data we can't read still goes by the IL, and so does `[<Extension>]`.

## How I know

- `fact_matrix_diff`: a generated library crosses the kind of declaration with which file writes the attribute (neither,
  source, signature, both) and whose attribute it is. F# is asked for each. Without the change, 94 of 256 facts are wrong.
- `signature_attribute_grid` (new): the names a program sees after opening such a library. 0 wrong.
- `assembly_entities_diff` now compares both attributes for every declaration it can match.
- Real packages (gate step `existence-index`): 1,135 assemblies and 2,469 declarations agree with F#. Without the change,
  11 are wrong, all in Fantomas.FCS 7.0.3 (`PrettyNaming.CustomOperations`, `XmlDoc`, `LayoutModule` and others).
- Not compared, because F#'s API doesn't describe them, and pinned by count: abbreviations and types that are left out of
  the generated libraries' comparison (7 + 46 abbreviations, 1 exception, 51 types), and 61 + 322 abbreviations and 328
  types in the real packages.

Each part undone on its own makes a test fail:

| Undone | Fails |
|---|---|
| taking the attributes from the signature | matrix, grid, `assembly_entities_diff` |
| "only FSharp.Core's own" | grid, `assembly_entities_diff` |
| the same in the existence index | `assembly_entities_diff` |
| an exception abbreviation's attributes | matrix, `assembly_entities_diff` |
| an abbreviation's `[<RequireQualifiedAccess>]` | matrix |
| caution for an exception abbreviation that opens itself | grid (2 wrong) |
| pairing abbreviations by their F# names | `assembly_entities_diff` |

## What the subagent found

It graded 23 libraries of its own (780 uses). The parent commit had 70 wrong and 295 right answers. The change it saw had
20 wrong and 329 right. None of the 20 was new.

It found 16 lost answers, all from `[<AutoOpen>]` exceptions. After opening a module with one we give no answer for earlier
names. F# does bring in its static members, and we can't list them.

## Since the first report

The review of #2104 found that a declaration which F# doesn't list was never looked at, and the same held here. So a
public declaration that F# doesn't list may no longer claim either attribute. Results:

- **Real packages:** no such claim in 1,135 assemblies, and all 2,469 declarations that we can compare agree with F#.
- **FSharp.Core** has seven internal ones, such as `PrintfImpl`, which its signature files leave out. An `open` in another
  assembly doesn't look at those.
- **A library linked in by `--staticlink`** keeps the IL's attributes for its own types, so there an attribute that only the
  `.fs` file has does count. A new test pins that. I ran a program against such a DLL: after an `open` of the namespace
  that both libraries use, we give no answer for any name that it could bring in, so nothing was wrong.

## Review round 1

1. **An exception abbreviation with a static of its own: right.** F# brings it in, and we answered with the earlier name. All
   exception abbreviations keep the caution again. **Cost:** 2 answers in the grid, and none in the packages: none of the 40
   exceptions in their 13 F# assemblies opens itself.
2. **The grid's cells that couldn't fail: right.** They ask for the exception's real member now, and there is a new kind, an
   abbreviation with a static of its own.
3. **Two abbreviations of one compiled name: right.** They are matched one to one by their F# names, and the fixture has such
   a pair.
4. **`fcs-dump`: right.** Both operations use one check now, which asks for FSharp.Core's own attribute.
5. **A cell where F# reports no use** now fails. None did.

No subagent this time: the one change to the product puts back a line of caution.

## Review rounds 2 to 4

All only about the comparison with F#, and nothing on what ships. Round 4 replaced the matching of rows that rounds 2 and 3 had
mended:

- **Either side is now a list with one line for each declaration:** its place, an abbreviation's F# name, the number of type
  parameters, and both flags. The lists must be the same. A module that we gave twice fails, and I checked that.
- **What one side leaves out on purpose has lines too,** and a manifest pins the 113 of them: 106 that our projection has no row
  for, and 7 of FSharp.Core's internals that its signature doesn't describe and that have one of the attributes. For the
  fixture with a library linked in, the one line of that library is pinned in the test.
- A difference is a failure and not left out if our own reading of the signature has the declaration, if both sides have it with
  other flags, or if it's a module.

Also from round 3: the grid uses the shared grader, which fails on `Unresolved`. My other three new grids already did.

The manifest and the comparison take about as many lines as the matching did, so it got simpler rather than shorter.

## Checks

On the final commit: formatting, Clippy for sema, this test and the grid: all pass, and so does the gate's `existence-index` step,
with 2,469 declarations in 1,135 assemblies alike, as before.

On the commit before that, with the same product code:

- Formatting, Clippy for the workspace, Clippy without features for cst, assembly, msbuild and sema, and strict rustdoc: all
  pass.
- `borzoi-assembly` and `borzoi-oracle-harness`: 1,414 passed.
- `borzoi-sema`: the library's 377 tests, and 893 others that I selected by name (attributes, libraries, opens, exceptions):
  all passed.
- The sweeps `resolve-corpus`, `infer-corpus-diff`, `infer-corpus-dump` and `attr-resolution`, and the gate's `resolution`,
  `existence-index` and `assembly-projection`: all pass, no manifest moved, 0 answers that differ from F#.

Left to CI: the rest of the sema suite and its other sweeps, the LSP's tests, `borzoi-corpus-diff`, and the rest of the gate.

This conflicts with #2467 in two lists of tests, `boundaries.tsv` and `main.rs`: keep both lines.

## Follow-ups worth an issue

All of these are wrong on `main` too.

- `open type` on a union in a library that is statically linked into another.
- A program with FSharp.Core statically linked.
- A dotted name through a module that opens itself (`Inner.value`).
- The internals of a library that names the program in `InternalsVisibleTo`.
- `type Holder = internal | Case`.
- `[<CompiledName>]` giving two declarations the same name in the IL.
- `[<Extension>]` is still read from the IL, so an attribute only in the `.fs` file counts there.
