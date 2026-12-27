# Is there one correct fix for borzoi's wrong names?

Written by `claude-opus-5-6`, 27 December 2026. borzoi at `fb138396d` (and `7fc3ba09f` for the code quoted), F#'s source at `9cfa00a311`, and FCS 43.13.101 for every run. Each statement says whether it was run, read or inferred. Everything is in `<study>/`; outputs are in `outputs/`.

## 1. Verdict

**Yes for the order of names and for how a path is read; no for what borzoi has to know first.**

- **Yes.** F#'s name environment is a small, closed structure: about a dozen kinds of addition into a dozen tables, and a handful of readers. Copying it makes order right with no rule for each pair of rivals. A 420-line copy of it (`v2/model.py` and the evaluation part of `v2/project.py`) disagreed with F# on none of 170,427 names in 4,733 random projects, in runs made after the last correction each needed. The environment itself was equal, entry for entry, at 1,449 places.
- **No.** A copy is only as right as what it is told each file and library declares. 18 of the 117 open name issues are missing facts or features, 4 of them needing type inference. And a reference that can't be read, or a type provider, hides names however good the model is.

76 of the 117 issues are settled by the copy. I'd replace the present walk by it, and stop fixing those 76 one at a time.

## 2. What F# does

*Read in the source, then held to F# by running (section 6).*

### The tables (`NameResolution.fs:408`)

| Table | Holds | Read by |
|---|---|---|
| `eUnqualifiedItems` | one thing for each name: a value, case, exception, or the list of types that can be constructed | expressions |
| `ePatItems` | one thing for each name: a case, exception, active pattern case or literal | patterns |
| `eModulesAndNamespaces` | a list for each name, newest first | paths, `open`, module abbreviations |
| `eTyconsByAccessNames` | a list for each name, newest first | paths, constructors |
| `eTyconsByDemangledNameAndArity` | one type for each name and number of parameters | annotations, attributes |
| the three `eFullyQualified…` tables | the same three for the root only | `global.` |
| `eFieldLabels`, `eIndexedExtensionMembers`, `eTypars` | record labels, extensions by the type they extend, type parameters | records, members, `'a` |

### The additions

| Addition | Where |
|---|---|
| a value | 1017 |
| an exception | 1612 |
| a group of types: constructor slot, cases, labels, `[<AutoOpen>]` statics, then the names | 1547, 1590 |
| modules and namespaces, opening those marked `[<AutoOpen>]` | 1643 |
| what a container holds: exceptions, types, values, then its modules | 1675 |
| a module abbreviation | 1626 |
| `open type` | 1371 |
| type parameters | 1738 |

### The order over a project

1. Each reference in turn: its root modules and namespaces, its root types, then its `[<assembly: AutoOpen>]`s (`CheckDeclarations.fs:325`, `6040`). The order of import isn't the command line's: `System.Runtime`, `FSharp.Core`, the rest of the framework, then the others (`CompilerImports.fs:2889`; seen in the captured environment too).
2. Each earlier file's root, or its signature's (`ParseAndCheckInputs.fs:1139`).
3. The file's own namespace, opened as any `open` is (`359`). Only the whole path is opened, not its parents.
4. The file's declarations and `open`s, as written. A nested module adds nothing outside itself until it ends.
5. A `rec` group instead adds by kind: modules, `open`s, types, exceptions, modules again, abbreviations, values (`1812`).

### Where it's "the last addition wins", and where it isn't

It is for the two tables with one thing for each name, and for a type with its number of parameters written. It isn't in these places:

- **Dotted expression** (`3509`): a *value* at the head beats everything, however old. Then each module of the name, newest first, until one holds the whole path. Then types, fewest parameters first. Then any other thing at the head.
- **Dotted pattern** (`3808`): types first, then modules.
- **Type path** (`4027`): every reading is collected, a type at the head first, and the one with fewest parameters is taken.
- **`open` and module abbreviations** (`2894`): every module of the path, not one.
- **Inside a module, in an expression** (`3372`): value, exception, case, type, submodule, then a case that must be qualified. In a pattern: case, exception, active pattern, value, type, submodule (`3726`).
- **Constructor slot** (`1560`): types that follow one another share it, and a value between them clears it.
- **Accessibility**: what can't be seen isn't added, except that a private union case is. If nothing is found, a path is read again with everything visible.
- **Attributes** (`11912` in `CheckExpressions.fs`): `XAttribute` is tried before `X`.
- **`nameof`**: as an expression, then a type, then a module.
- **Type inference decides** members after a value, overloads, record labels where the type is known, how many arguments of an active pattern are parameters, and which custom operations a builder has. Those, and nothing else that I found, feed types back into names. All but the active pattern stay inside one expression.

**Laws** (the first two checked by running, the third follows from them):

1. *By name.* What an addition does to a name depends only on that name in what is added. So nothing has to be built up: a lookup can ask the additions newest first. A lazy log and the full tables gave the same answer on 613,333 of 613,359 lookups. The other 26 were needless declines, in one project where my harness handled a `rec` group badly.
2. *Untouched marks don't matter.* Mark each place where something unknown may have been added. If a reader finishes without coming to a mark, the answer is the same whatever the mark hides.
3. *So a decline is simply a read of a mark.* No separate rule says when to decline.

### Quirks that a hand-made rule would miss

All were run:

- An `open` in a `namespace global` block stays in force for the next block of the file.
- An exception at the root is a type in later files, and not a constructor.
- In a library, a namespace spread over files holds the *later* file's declarations first, so the earlier file's win.
- `[<assembly: AutoOpen("F2.Y")>]` means the type `Y`, not the module, where both exist.
- In a `rec` module the *first* of two values that share a pattern name wins.

## 3. What borzoi does

*Read.*

- **Bare names** come from a frame ordered by source position, close to F#'s.
- **Dotted expressions** go through seven channels in a fixed order (`resolve_long_ident`, `lookup.rs:3750`): this file's type's case, its static, a case past the project's `open`s, this file's modules, the project's modules by longest prefix, an earlier file's exact path, an earlier file's case. Then come the libraries, by a ladder: explicit `open`s, implicit ones, own namespace, root. Each channel has guards against the others.
- **Type names and patterns** have separate code of the same kind.
- **References** are folded as package, framework, F# projects, C# projects (`crates/lsp/src/semantic.rs:3787`), which isn't F#'s order.

F# has one function for each position over the same tables. borzoi has a rule for each pair of sources, and an issue is filed for each pair whose rule is wrong or missing.

State that takes part in names: 18 fields of open scope, 15 of lexical scope, 37 file indexes, 42 project indexes, and most of `AssemblyEnv`'s 46. F# has 16 fields and a tree of what is declared.

**The 66 reasons to decline**, sorted by reading their descriptions:

- **15 because borzoi knows less than F#:** `IncompleteAssemblies`, `DroppedTypeCouldRoot`, `ManifestSurfaceUncertain`, `UnknowableAbbreviationShadow`, `AliasTargetUnchaseable`, `AliasOwnedTail`, `AbbreviationOpaque`, `OpenFoldResidue`, `AssemblyCaseUntargeted`, `AttributeUnrulable`, `EntityAttributed`, `CaseTypeAttributed`, `CustomOperationMayTake`, `CustomOperationsUnknown`, `OpenedOverloadSet`.
- **Three that are the marks themselves:** `OpaqueOpen`, `OpaqueValueHead`, `OpenBarrierStaled`.
- **The other 48 or so because the model differs:** for example `ValueEvicted`, `HeadSlotUnordered`, `ProjectPathShadow`, `SelfModuleShadowed`, `ContestedRooting`, `QualifierArityNamesake`, `RecursiveModuleHead`, `OpenFoldCollision`, and the four `EarlierType…`.

## 4. borzoi beside the copy

*Run.* 778 random projects about three contested names, 29,335 probes:

| | borzoi `main` | The copy |
|---|---|---|
| Right answers, where F# names a declaration | 2,381 | all |
| Wrong answers | 27, and 4 where F# has none | 0 |
| Declined, where F# names a declaration | 6,558 | 0 |

The comparison flatters the copy. These programs are all contest, nothing in them is unknown, and the copy gets them as data, where borzoi parses text. It shows that the order model costs answers as well as making wrong ones. It says nothing about how common either is in real code.

## 5. The issues

**(a) Settled by the replay: 76** (47 wrong answers, 29 missing answers). "run": a program of the issue put through F# and the model, which agree. "text": put through F# only.

| Issue | Today | What settles it | Checked |
|---|---|---|---|
| #2241 sema: `open type` of a class doesn't note the nested types it inherits, so a name goes to the root's type | wrong | `open type` adds inherited nested types (NameResolution.fs:1274, 1459) |  |
| #2235 sema: a module that declares an active pattern gets no answer for any class constructed without `new` | declines | an active pattern puts only its cases in the pattern table | run |
| #2224 sema: a path through an abbreviation that an error-level Obsolete refuses is answered, and so are the names before a refused type | wrong | every entity on the path is checked (2793) | text |
| #2223 sema: a file's names are answered as if only the opens written above them were in scope (rec blocks, namespace global, a namespace an AutoOpen module lends) | wrong | order of additions: rec, `namespace global`, root AutoOpen | run |
| #2216 sema: a type and a generic type of its name are told apart by scope, where F# goes by their type parameters | wrong | fewest type parameters first, over all scopes (2835); a type with no constructor is passed over | run |
| #2212 sema: `open FSharp.Collections` (without `Microsoft.`) is ignored, so `List<int>` can be answered as .NET's list | wrong | `Microsoft` is opened at import as if it were a root (CheckDeclarations.fs:6051) | text |
| #2206 sema: a library's module is answered as the first name of a path that F# reads elsewhere, where it holds a generic type | wrong | a module that lacks the rest of the path is passed over | run |
| #2205 sema: what another library adds to `Microsoft.FSharp.Collections` is taken to be open in every file | wrong | the assembly-level AutoOpen opens one library's part of a namespace (6011) | text |
| #2196 sema: a path written in full passes over a union case that shares its name with a namespace | wrong | inside a namespace: value, exception, case, type, then module (3372) | run |
| #2195 sema: a module abbreviation is read before a module of its name that a later `open` brings | wrong | an abbreviation is one more entry of the module table (1626) | run |
| #2191 sema: a capitalised name that a module's own pattern binds is answered with whatever else has the name | wrong | the pattern table says whether a capital is new | run |
| #2172 sema: the last argument of an active pattern whose name can't be placed is taken for a new name where it is a parameter | wrong | the pattern's name is placed |  |
| #2168 sema: a union case's name in an active pattern's parameter is read as the case where a function or value hides it | wrong | an argument is read as an expression once the pattern is placed |  |
| #2157 sema: under an unread reference, the last argument of a pattern head that nothing explains is taken for a new name | wrong | a mark: declines |  |
| #2153 sema: `A.B` binds this file's module `A` where F# takes an auto-opened value `A` | wrong | a value at the head beats every module (3605) | run |
| #2147 sema: in a `rec` module or namespace the later of two declarations takes the name, where F# goes by kind | wrong | a rec group adds by kind (CheckDeclarations.fs:1812) | run |
| #2146 sema: a path that the last opened module of its name lacks is answered from the root's module | wrong | modules of the name are tried newest first until one holds the rest | run |
| #2145 sema: a path into a module looks for a module of the next name before a value or a type of it | wrong | order inside a module (3372) | run |
| #2144 sema: opening a namespace ranks its names without the ones borzoi can't identify, so an older one can win | wrong | a namespace is opened file by file, oldest first | run |
| #2143 sema: `type W = X` may declare a case `X`, and a dotted `X.Red` takes that for certain and passes over a value | wrong | abbreviation or union: one lookup at the declaration (2645) | run |
| #2142 sema: a dotted name misses a module inside an opened namespace's `[<AutoOpen>]` module, and answers with one opened earlier | wrong | AutoOpen modules enter with their container (1643) | run |
| #2119 sema: with a project type called AutoOpenAttribute, an [<AutoOpen>] module's value no longer hides a library's module of its name | wrong | the attribute is looked up where it is written | text |
| #2116 sema: a type path through an opened union reaches the class compiled for one of its cases, where F# uses another namespace's type | wrong | no case class is in the tree |  |
| #2115 sema: a path is taken to mean the module where an extension on the type of that name supplies the member | wrong | module lacks the member, so the type is read; extensions are a table of the environment |  |
| #2112 sema: a module declared after an `open` loses its name to the opened namespace's module of that name, from an earlier file | wrong | last addition | run |
| #2109 sema: in a file that opens no project module, a library name is taken from the first scope that resolves it | wrong | same, six of seven rows; the friend's internals also need #999 |  |
| #2108 sema: a namespace implied by a longer module header doesn't take its name from a library type | wrong | a header's namespaces are entered | run |
| #2103 sema: a type position that names an exception of the same file answers a library's type of that name | wrong | an exception is in the type tables (1684) | text |
| #2101 sema: a class that a library declares in the file's own namespace should take its name from a value opened in every file | wrong | own namespace after imports (359) | run |
| #2097 sema: a library's unit of measure should take its name from an earlier union case or value | wrong | a unit takes the constructor slot (1560) | text |
| #1996 sema: a same-file type outranks a module of the head's name that an open brings in from a referenced assembly | wrong | modules before types at a dotted head | run |
| #1989 sema: a parameter of an active pattern from the namespace's own auto-opened module is bound as a new name | wrong | the pattern is found, and with it its written parameters |  |
| #1981 sema: after an `open` of one of the project's own modules, `List.map` and `DateTime.UtcNow` have no answer in that file | declines | an opened module of the project is one more contributor |  |
| #1962 sema: under an unread reference, the arguments of a pattern head an `open` may rebind are read by the file's own declaration | wrong | a mark: declines |  |
| #1953 sema: a signature's union case wins over an auto-opened value, and over a companion type's case | wrong | the signature's tree, same order | run |
| #1939 sema: a project module hides FSharp.Core's type of the same name | declines | modules aren't in the type table | run |
| #1851 sema: under an unread reference, a name from an earlier file still commits after an `open` that could rebind it | wrong | a mark under each `open`: declines |  |
| #1845 sema: a module declared before an `open` keeps its name over the opened namespace's module of that name | wrong | last addition | run |
| #1778 sema: qualified and type names go through a fixed tier ladder that FCS doesn't have, with 22 pinned wrong answers | wrong | the general issue: this design |  |
| #1425 sema: a same-file type head over-declines beside a container that cannot take its residual | declines | as #2146: the container is asked for the rest | run |
| #1415 sema: a same-file type's static member or case outranks a project namespace of the head's name | wrong | namespaces before types at a dotted head | run |
| #1403 sema: a rejected exception abbreviation still defines its case | wrong | a definition F# refuses adds nothing | text |
| #1402 sema: open type global hides the bindings before it | declines | an `open` F# refuses adds nothing |  |
| #1398 sema: a bare global augmentation head withholds the escaped class's own members | declines | a head that names nothing extends nothing |  |
| #1362 sema: a global-rooted type path, expression path or open type declines past the marker | declines | the root tables (`eFullyQualified…`) | run |
| #1358 sema: a global-rooted single identifier declines; FCS reads it from the root in a type and as the bare name in an expression | declines | same; one name after `global` in an expression is a bare name (3523) | run |
| #1357 sema: a same-file type's static member outranks a referenced namespace of the head's name | wrong | as #1415 |  |
| #1355 sema: an earlier file's root-namespace member outranks an assembly's enclosing-namespace reading | wrong | own namespace after the root | run |
| #1351 sema: a rooted augmentation head's root-path decl makes the augmented type's module non-enumerable | declines | no list of paths to confuse |  |
| #1339 sema: a module-qualified union case of a referenced assembly declines in expression position (Lib.M.UC 1) | declines | path readers | run |
| #1336 sema: a qualified path through an implied-suffix module commits the companion type, not the module | wrong | module before type at a dotted head; type first in a type path | run |
| #1334 Augmentation head shadow ignores recursive-group scoping: forward calls commit wrongly, nested modules over-decline | wrong | extensions enter with their rec group |  |
| #1329 Augmentation head shadow outside its module ignores whether the reader can see the extension | declines | extensions enter by scope |  |
| #1320 Augmentation head shadow misses a head that names its type through an open, the enclosing scope or the root | wrong | extensions are kept by the type they extend, not by its spelling |  |
| #1000 sema: under an unread reference, an open after a project declaration still commits to the declaration | wrong | a mark under each `open`: declines |  |
| #983 sema infer: key the extension universe by receiver type, so a BCL extension's name doesn't decline every same-named call | declines | the extension table is keyed by the type |  |
| #802 sema: model the record-label table beyond the file's own records | declines | `eFieldLabels` is filled by the same additions |  |
| #794 Inference: name-key the extension-scope gate's presence-based flags (788 bindings declined) | declines | what is in scope is known exactly, or marked |  |
| #475 sema: measure whether the ordinary cross-file type-qualified case channel shares the assembly-contender hazards | declines | the asked-for measure is not needed |  |
| #473 sema: module-qualified union-case patterns (match u with Lib.X) never commit | declines | the pattern reader (3808) | run |
| #472 sema: a require-qualified case has no qualified path, so N.Case falls through to an older fragment's case | wrong | a case that must be qualified is still found by a path (3466, 3731) | run |
| #68 Project-type members: residual boundaries | wrong | the slot, and values at the head |  |
| #67 Project-type members Stage 5: extension-member emit | declines | extension table |  |
| #66 Project-type members Stage 4: D2 absence backtracking (Bexpr retirement) | declines | a type's own members listed, or marked |  |
| #65 Project-type members Stage 3: cross-file member-export table | declines | the tree holds them |  |
| #61 Open precedence: member-existence-aware qualifier precedence | wrong | as #2146 | run |
| #59 Implicit-open placement for namespace-level exceptions/union cases | declines | implicit opens add what any open adds |  |
| #58 Bare-name slot eviction option B (constructible type / literal) | declines | the constructor slot |  |
| #56 open <asm module>: precedence-aware incomplete-prefix veto | declines | marks have a position |  |
| #54 open <asm module> Slice B: submodule dotted heads | declines | a submodule is in the module table |  |
| #53 Head-slot eviction Stage 2: assembly-member resolution | declines | the slot |  |
| #51 FSharp.Core: assembly-scoped namespace opens | declines | as #2205 |  |
| #50 FSharp.Core: open the module-shaped AutoOpen entries | declines | same additions |  |
| #48 Export-decl Stage 4: convergence (optional) | declines | one tree in place of the lists |  |
| #42 Accessibility: resolve the hidden fold for extern / active-pattern producers | declines | externs and active patterns are values in the tree |  |
| #41 Accessibility: model project type constructors in straddle/collapse | declines | the slot |  |

**(b) Needs information or a feature that no model of order supplies: 18** (14 from the reader or its input, 4 from type inference)

| Issue | What is missing |
|---|---|
| #2246 sema: a type that a type provider supplies is unknown, and its name goes to another type | reader: what a type provider supplies |
| #2207 assembly: a type with a unit-of-measure parameter is taken for one with fewer parameters | reader: units among a type's parameters |
| #2201 assembly: a unit defined through another (every SI unit symbol) is not read, and its name goes to an older type | reader: units defined through units |
| #2198 sema: a property used through its accessor (`T.get_P ()`) goes to an older type's method | reader: accessors as members |
| #2197 assembly: a property or literal renamed by `[<CompiledName>]` is known only by its metadata name | reader: F# names of properties and literals |
| #2171 assembly: functions that share a `[<CompiledName>]` lose their F# names, and a use of one goes to something older | reader: F# names of functions with one compiled name |
| #2169 sema: a named argument's label is taken for a same-named value in an indexer, after a dot-lambda, and in a union case | inference: the callee's parameter names |
| #2156 sema: an active pattern whose body is a function is split by the parameters it writes, not those it takes | inference: how many parameters a pattern takes |
| #2114 sema: a static method call names the type's own method where F# picks a base class's or an extension's overload | inference: which overload |
| #2107 sema: a base class's protected static loses to a public namesake from another namespace | reader: protected members, and who sees them |
| #2104 sema: a library's private union case should take its name from an earlier value or case | reader: private cases, which still take their name |
| #1945 sema: voidptr, nativeptr, byref and ilsigptr are taken to name nothing | reader: abbreviations of inline IL |
| #1847 sema: `let (Near x) = 3` at module level makes `x` a new binding where `Near` is an active pattern that takes `x` as an argument | inference: same, and it decides what a module declares |
| #1103 An open of a source-read project reference's module is never enumerated | input: a reference read from source, as a tree |
| #999 sema: narrow the friend-assembly grading from wholesale-unread to per-name contest | reader: a friend's internals by name |
| #998 sema: a referenced union's internal-representation cases are invisible, but FCS binds them for a non-friend | reader: internal cases, as #2104 |
| #151 Implement: .fsi signature files restrict the paired .fs's cross-file exports | feature: signatures (the replay takes the signature's tree) |
| #108 Active-pattern shape Stage 3b: assembly-side AP shape | reader: parameters of a library's active patterns |

**(c) Something else: 23**

| Issue | What it is |
|---|---|
| #2229 sema: a library function given the wrong number of type arguments is answered, where F# records nothing (FS0687) | a check after resolution (FS0687) |
| #2190 sema: inference names a static member through an F# exception's name, where F# reports an error | inference asks for a type by an exception's name |
| #2167 sema: in a sequence expression, `let! f x = …` defines a function, and its parameter is taken for a new name below | walk: `let!` in a sequence expression |
| #2158 sema: a quotation given to an active pattern among a function's parameters doesn't see the earlier parameters | walk: scope of a pattern's quotation |
| #2155 sema: the argument of a `nameof` pattern is taken for a new name | walk: `nameof` pattern |
| #2154 sema: an or-pattern that spells one name as a parameter and as what it binds pairs the wrong two | walk: pairing in or-patterns |
| #2140 sema: `op_Equality a x` names an argument, and we resolve `a` as a value | walk: `op_Equality a x` |
| #2136 sema: an active pattern defined by a quoted name, or as a parameter, is unknown to the walk | walk: two ways to define an active pattern |
| #1857 sema: a type parameter is recorded at its `<'k>` list where F# places it at an annotated lambda in the body | where F# places a type parameter |
| #1850 sema: overload resolution looks up `op_Implicit` on whichever type is listed first at a primitive's path | types known by path only, in overloads |
| #1849 sema: overload resolution's check for two types at one path misses an internal type and a type under another source name | same |
| #1848 sema: a member's type from an unlisted assembly is read as another assembly's type at the same path | same |
| #1846 sema: a qualified path to an earlier file's exception commits the exception where F# binds the class declared before it | not valid F#: FS0037, a class and an exception of one name. Close |
| #1783 sema: half of what the LSP declines needs no type inference (qualifiers, signature files, field labels, type parameters) | a list of missing features; the first (qualifiers) comes with the replay |
| #1782 sema: an assembly env is told what it is missing after it is built, so forgetting to say leaves it claiming completeness | needed first by any design: say what is missing when the env is built |
| #1711 sema: a one-line let … and … group exports only its first binding | export list of a one-line `and` |
| #1416 sema: a type definition headed by a bare global is interned as the escaped global type | the raw keyword `global` read as a name |
| #1397 sema: type T = global declines a later escaped global name | same |
| #1111 An unplaced local attribute type has no path, so its binding declines | on a parked branch; a tree gives the path |
| #514 sema: an open whose abbreviation names a type its CCU lacks adds nothing in FCS, but we fold its names | F# gives up an `open` whose import fails |
| #105 Interface walk IW-3: re-declaration hiding, qualified-path precision, inherited dot-completion | interface members |
| #71 Emit FS0892 on open of a [<RequireQualifiedAccess>] module | a diagnostic (FS0892) |
| #60 Open precedence: cross-file module-alias declarations | F# doesn't do it: an abbreviation isn't visible in later files (FS0039). Close |

**Not about what a name refers to: 78** (inference, comparators, test tools, performance, the LSP, msbuild): #2274, #2248, #2236, #2230, #2215, #2139, #2128, #2125, #2122, #2084, #2081, #2076, #2029, #1951, #1946, #1886, #1881, #1877, #1876, #1871, #1800, #1631, #1611, #1553, #1517, #1499, #1497, #1479, #1476, #1474, #1457, #1453, #1449, #1430, #1423, #1422, #1407, #1367, #1360, #1348, #1344, #1340, #1337, #1328, #1221, #1220, #1206, #1152, #1123, #1121, #1120, #1113, #1089, #1048, #1020, #1016, #1007, #874, #864, #863, #836, #835, #834, #795, #706, #704, #695, #680, #525, #33, #32, #31, #30, #29, #28, #27, #25, #24.

**The numbers alone.** (a): #2241, #2235, #2224, #2223, #2216, #2212, #2206, #2205, #2196, #2195, #2191, #2172, #2168, #2157, #2153, #2147, #2146, #2145, #2144, #2143, #2142, #2119, #2116, #2115, #2112, #2109, #2108, #2103, #2101, #2097, #1996, #1989, #1981, #1962, #1953, #1939, #1851, #1845, #1778, #1425, #1415, #1403, #1402, #1398, #1362, #1358, #1357, #1355, #1351, #1339, #1336, #1334, #1329, #1320, #1000, #983, #802, #794, #475, #473, #472, #68, #67, #66, #65, #61, #59, #58, #56, #54, #53, #51, #50, #48, #42, #41. (b): #2246, #2207, #2201, #2198, #2197, #2171, #2169, #2156, #2114, #2107, #2104, #1945, #1847, #1103, #999, #998, #151, #108. (c): #2229, #2190, #2167, #2158, #2155, #2154, #2140, #2136, #1857, #1850, #1849, #1848, #1846, #1783, #1782, #1711, #1416, #1397, #1111, #514, #105, #71, #60.

48 of these issues were put through F#: 31 in class (a) also through the copy, 7 more in (a), 7 in (b) and 3 in (c). F# did what each issue says, except in #1846 and #60, which can be closed. I'd expected #1846 to break the theory, as it says that F# prefers a class to an exception of its name. F# rejects the program.

Four in (a) are settled only by declining: #1000, #1851, #1962 and #2157, all under an unread reference (section 8). For #2114's kind, the copy says whether an extension is in scope, and not which overload is chosen.

## 6. How the copy was tested

*Run.* The generator makes projects of two to four files about `X`, `Y`, `Z`, `N` and `M`: namespaces split over files and blocks, nested, `rec` and `[<AutoOpen>]` modules, classes with and without constructors, interfaces, records, unions, enums, abbreviations, generic types, exceptions, literals, active patterns, `open`, `open type`, module abbreviations and `global.`. Probes are expressions, patterns and annotations of one to four names.

| Run (after the last correction it needed) | Projects | Named as F# does | New name, as F# | Nothing, as F# | F# silent | Wrong |
|---|---|---|---|---|---|---|
| plain, with `rec` | 1,036 | 11,225 | 2,088 | 24,499 | 940 | **0** |
| with `private`, and `rec` | 2,032 | 20,786 | 4,336 | 47,870 | 1,782 | **0** |
| with signature files (2,418) | 1,368 | 13,187 | 2,873 | 33,034 | 1,090 | **0** |
| over two compiled libraries, with assembly-level AutoOpen | 297 | 6,288 | 296 | 3,945 | 660 | **0** |

"F# silent": the copy finds a thing that F# then refuses and doesn't record. All but a few are patterns, such as a constructor used as one. A real version needs F#'s check after the lookup.

**Whole environments.** FCS keeps the environment of every use, and reflection reaches it. At 1,449 places in about 430 projects, the seven tables I compared were equal in every entry for the five names (15,255 entries, `envcmp.py`).

**Real libraries.** I folded FSharp.Core and the framework, 168 references, under five sets of `open`s and compared every key (`outputs/envreal.txt`):

- expressions 1,992 names, patterns 225, types 1,474, types by number of parameters 1,754: no differences, leaving out `<Module>`, which my input lacks, and how `lazy` is quoted;
- modules and namespaces: 282 of 295 equal. The other 13, and 17 that only F# has, are FSharp.Core's namespaces with nothing public in them, which FCS's public view leaves out of my input, and a repeated entry for `FSharp`.

**With things hidden.** Random containers and types were marked and part of their contents removed. In 16,000 projects, every one of about 930,000 answers still given was right.

### What I had to correct on the way

This is the best evidence of how the approach fails. Each mistake was found by a few hundred random programs, and each correction was to copy a line of F# that I had skipped or guessed:

1. a type path with the wrong number of arguments falls back to any (`4075`);
2. two active patterns with one case name in a module: the last wins (`142`);
3. values of a `rec` group are added backwards;
4. `open type` of a generic type without arguments is an error;
5. a library's files are merged newest first;
6. assembly-level AutoOpen goes by the name in the metadata (two corrections).

**And twice, in the version with marks, my reader looked at a list with something missing and never asked for the mark.** Four wrong answers in 6,000 projects showed the second. So law 2 holds only if the marks can't be passed by accident: the accessors must return `borzoi-verdict`'s `Lookup`, never an `Option` or a list.

### Counterexamples I looked for

| Tried | Result |
|---|---|
| Is some pair of declarations ranked by something other than the log? | None, over the kinds above |
| Does a type's kind, which needs checking, feed the slot? | Yes, but it follows from its declaration, attributes and abbreviation |
| `type W = X`: abbreviation or union? | Settled by one lookup in the same environment |
| Do attributes need the environment that they change? | Yes (#2119). They are looked up where written, so there's no circle outside `rec`. I didn't test attributes inside `rec` |
| Does type inference change what a *module* declares? | **Yes**, in one case: `let (Near x) = 3` (#1847) |
| Can an error undo additions? | **Yes.** An unresolved `open type` abandons its `rec` group, and an import error abandons an `open` (#514). Code in error needs its own rules |
| Does an unknown thing matter below the answer? | **Yes** for types: one with fewer parameters wins from below. The reader then goes on, and meets the mark |

**Not in the copy, so not tested:** extension members, C# accessibility and nested types, friends' internals, type providers, units, record labels as looked up, computation expressions, scripts, damaged files, class members and local scopes.

## 7. The designs compared

| | Right by construction? | Needs | Unknown things | Speed and edits | Deletes |
|---|---|---|---|---|---|
| **Replay F#'s environment, with marks** | Order and reading: yes, once copied. Contents: no | a tree for each file and library, the import order | one rule: reading a mark declines | lookups by name over a log; a file's tree is what later files compare | most of the walk |
| **Correct the present tiers** | No: a proof for each pair | the same facts | a guard for each pair | as today | nothing |
| **Answer only when one thing could be meant** | Yes, given a full list of what is in reach | names at every accessibility; no order | the same marks | cheap | the order code, for the forms it covers |
| **Ask FCS** | Yes | .NET, exact options, a loadable project | an unread reference is an error | 11 s for a first check here, on a busy machine | borzoi's reason to exist |

- **Correcting the tiers** has a trap that #2144 records: putting F#'s order into one place gave 11 new wrong answers in 1,200 programs, because declines elsewhere had been hiding another fault.
- **"One thing"** ("one place" in #1981) is sound for the same reason as law 2, and needs the same facts. It's a good stopgap. As the whole answer it declines exactly where F# has a rule and borzoi could give it: `List`, `Option` and `Result` modules of one's own beside FSharp.Core's.
- **FCS** should stay what it is, the reference.

**Is it "the" design?** For exactness, any other model must give the same answers as F#'s tables, so it can differ only in form. That's an argument and not a proof that nothing simpler exists.

**How to test it.** Compare tables, not only the names a file mentions (#1113). A wrong table is found even when no program happens to use the entry, and it names the addition at fault.

## 8. Limits

- **Unread references.** Such a reference may add any name to any namespace, so strictly every name written before an `open` declines. One such decline, for the arguments of active patterns alone, lost 5,308 answers in one project (#2157's text; not checked).
- **Type providers.** They are imported after FSharp.Core and may add a namespace called `List`. Strictly, most library names in such a project decline. borzoi knows nothing of providers today (#2246).
- **The reader.** Twelve issues in (b) are facts that it drops, renames or can't see. Comparing tables on real DLLs would list the rest.

## 9. The path

**Step 1, tests only. Nothing that borzoi answers changes.**

- an operation in `fcs-dump` that prints F#'s tables at a use (about 60 lines here, `oracle/Program.fs`; it relies on FCS's internals, and fails loudly if they change);
- a new module in `sema`: a tree for each file, taken from the syntax, and for each library, from `AssemblyEnv`; the log; the readers; the marks;
- two checks: random projects, and every name use in the real projects that the whole-project gate already has.

**It's proved wrong if any of these holds:**

- a table differs, and the reason is not a line of F# that wasn't copied, or a mark above it;
- in real projects with every reference read, it loses more than about 0.5% of today's right answers;
- it costs more than about 10% more instructions than today's walk.

The two figures are proposals. The share of real names that lie under a mark is what I could not measure, and it decides most.

**Then, each landing on its own:**

2. Say what is missing when the env is built (#1782), and pass references in F#'s import order.
3. Type names, type paths, attributes and `open` paths move to the replay. The 22 pinned wrong answers of `tier_order_diff` should go.
4. Dotted expressions with their qualifiers (3,137 declines in #1783), then patterns, then bare names.
5. Later files read trees instead of the 42 project indexes, and a signature simply supplies the tree.
6. Delete the ladder, the vetoes, `value_slot`, the source-position lists and the generations.

Before each of 3 and 4, run both on the real projects and hold every difference to F#. Move a whole lookup each time, never one tier. Old and new live side by side from 3 to 6, and the old code should take no name fixes meanwhile. The files whose main work is order (`lookup.rs`, `types.rs`, `assembly.rs`, `contributors.rs`, `open_certify.rs` and six small ones) have about 10,600 lines of code. I infer that most would go, and haven't measured it.

**Work in progress.** From #1981: the library half of the branch, or of "one place", would be thrown away at step 4 (869 lines of code, by that review's count). Its grids and its index of names at every accessibility stay useful. The parked branches for #1939 and #2144 would not be taken up again.

**Issues.** Class (a) waits. Class (b) should go on, since every design needs those facts. In (c), close #1846 and #60.

**If step 1 fails:** land "one place", extend it to every file (#2109 has the measured cost: 244 of 75,980 names), and decline contests as a policy.

## 10. Decisions for the owner

1. **Replace the walk, or keep correcting it?** I recommend step 1 now, and no more class (a) fixes until it reports.
2. **#1981: land "one place" as a stopgap, or wait?** It gives back library names in ordinary files now, and costs reviews of code that will later go. I'd wait for step 1 and then decide.
3. **What may borzoi assume about what it can't see?** For unread references and type providers, strictness costs most answers in those projects. The other choice is a named assumption, as was made for the SDK's own folder.

## 11. What I'm unsure of

- The cost in answers, time and memory on real projects.
- Whether borzoi's reader supplies everything the tree needs.
- The issues in (a) with nothing in the "Checked" column: sorted by reading.
- The order of packages and project references on the command line. I only saw the framework's.
- FCS 43.13.101 is not exactly the source I read, though nothing I ran showed a difference.

## 12. Files

- `v2/model.py`, `v2/project.py`: the copy and its evaluation. `v2/gen.py`, `v2/libs.py`, `v2/sigs.py`: generators and runs. `envcmp.py`, `v2/envreal.py`: environments.
- `lazyenv.py`, `lazyrun.py`: the log with marks. `baseline.py`: borzoi's `main` (the build is deleted; `nrreplay/` has its source and binary).
- `issues_check.py`, `extra1.py`, `extra2.py`, `probes_text.py`: issue programs, with their output in `outputs/`.
- `oracle/`, `oracle2/`: the tools that ask F#. `env.sh` sets the paths.
