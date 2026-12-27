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
