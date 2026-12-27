# #2208: facts for the find-references check's redesign

**Scope.** Facts only, in a scratch copy; nothing is built.

**Base.** The scratch copy is on `594df2650` (the check as of round 3's review). It adds three things, in `scratch.diff`:
- `fcs-dump`'s `uses-project` records print F#'s `SignatureLocation` and `ImplementationLocation` for every record, plus the symbol's .NET class (property, getter, setter and abstract flags for values);
- corpus-diff writes every record's facts to a TSV;
- corpus-diff writes each of the check's symbol groups, with its outcome.

**F# version.** FCS 43.13.101 (FSharp.Core 11.0.101), the version `tools/fcs-dump` pins.

**Inputs.** The six pinned projects, and a probe project (`probe/`). `analyse.py` makes every number below from the two TSVs; its output is in `analyse.out`.

**How the run was checked.** The scratch run over the corpus gives 0 divergences. Its graded symbols, 8,198, and their outcomes, 6,337 agree / 337 differ / 1,524 refused, are round 2's.

## 1. F#'s own link between a signature and its implementation

### How it reads

**For a symbol with no partner,** `SignatureLocation` and `ImplementationLocation` both hold the symbol's own place, not `None`. So "linked" below means the other location is a different place, in a file of the other kind.

### The probe (`probe/X.fsi`, `X.fs`, `Use.fs`)

| Shape | F#'s link |
|---|---|
| `member R: int with set` in the signature; getter and setter in the implementation | The setter links both ways (`X.fsi:53` ↔ `X.fs:80`). The getter, which the signature does not name, does not link. The property symbol (`IsProperty`) links neither way; only its accessors do. |
| `member P: int with get, set` | getter and setter each link both ways |
| Overloads `M: x: int -> int` and `M: s: string -> int` | each overload links to its own implementation |
| `abstract Area` and `default Area` | each links to its own |
| `member Named: renamed: int -> int`, implemented `Named(original: int)` | the implementation's parameter `original` links to the signature's `renamed`; the signature's parameter links to nothing |
| `val f: other: int -> int`, implemented `let f (original: int)` | the same: implementation → signature only |
| Types, union cases, fields, modules, constructors | link both ways |

### Declarations in signature files, over the six projects

A declaration is a record at its own declaration place.

| F# symbol | linked | no link |
|---|---|---|
| entity (type, module) | 60 | 0 |
| field | 12 | 0 |
| union case | 54 | 0 |
| value or member | 178 | 0 |
| abstract member | 58 | 0 |
| abstract getter | 8 | 0 |
| constructor | 1 | 0 |
| **type parameter** | 0 | **260** |
| **parameter** (`FSharpParameter`) | 0 | **100** |

- **Type parameters:** each `val` declares its own; F# links none.
- **Parameters:** F# links none from the signature's side. The implementation's parameter links to the signature's: 54 of the 100 are reached that way. The other 46 belong to signature-only shapes (abstract slots, delegates and the like); I didn't break them down further.

### F#'s pairs and the check's join

A pair is (signature declaration, implementation declaration) by place.

| | Pairs |
|---|---|
| F# links | 425 |
| The check joins | 337 |
| Both | 337 |
| **The check joins, F# does not** | **0** |
| **F# links, the check does not** | **88** |

The 88:
- **54 signature parameters**, from the implementation's side. All 54 have the same name on both sides; the corpus has no renamed parameter, so the probe is the only evidence for renaming.
  - The check classes the signature's parameter as "other kind" and does not grade it.
  - It grades the implementation's parameter as a value; all 54 agree.
- **32 modules:** not graded by class.
- **1 namespace:** not graded by class.
- **1 constructor** (`IncrementalBuilder.fsi:474` → `IncrementalBuilder.fs:48`): not graded by class.

**So on this corpus the join by name makes no pair F# doesn't.** Every pair it misses is of a symbol it doesn't grade. F#'s link also covers what the join can't:
- renamed parameters;
- a property's setter whose signature has only the setter. This is round 3's third finding: the join by `XmlDocSig` misses it, and F# links the setter.

## 2. What the stricter rule leaves to grade

**The rule:** a declaration place is graded only if all of F#'s records pointing to it are of one kind (`member`, `type`, `unioncase`, `field` or `genericparameter`), and none is a constructor's or compiler-generated. A symbol stays if every one of its declarations passes.

| | Now | Under the rule |
|---|---|---|
| Graded symbols | 8,198 | **8,188** |
| Lists that agree | 6,337 | 6,329 |
| Lists that differ | 337 | **335** |
| Lists refused | 1,524 | 1,524 |
| Places where a list differs | 2,507 | 2,478 |
| Places behind a signature | 507 | **505** |

By class: values 5,822 → 5,822, type parameters 1,085 → 1,085, fields 538 → 538, union cases 505 → 503, types 248 → 240.

The 10 it drops:

| Symbol | Class | Records at its place | Now |
|---|---|---|---|
| `LinkedTrieBuilder` (`LinkedTrie.fs`) | type | type + constructor | agrees: 0 places, a false empty list |
| `PackedTrieBuilder` | type | type + constructor | agrees: 0 places |
| `ExpectBuilder` (`Builder.fs`) | type | type + constructor | agrees: 0 places |
| `FinalizerAction` (`Gc.fs`) | type | type + constructor | agrees: 0 places |
| `IncrementalImpl` | type | type + constructor | agrees: 0 places |
| `CleanupTracker` | type | type + constructor | agrees: 0 places |
| `Type` (`Type.fs:118`) | type | type + constructor | differs: 27 places |
| `IncrementalBuilder` | type | type + constructor | differs: 2 places |
| `Top` (`Types.fs`) | union case | union case + its tester `IsTop` | agrees: 0 places |
| `Disallowed` | union case | union case + its tester `IsDisallowed` | agrees: 0 places |

**`LinkedTrieBuilder` checks out as the coordinator described.** F#'s records at its place are the type's declaration and the constructor's declaration. Its one use, at `PackedTrieBuilder.fs:243`, is recorded as the constructor's. So the type's expected list is empty, the server's empty list "agrees", and the constructor isn't graded. `Top` and `IsTop` are the same shape: `IsTop`'s record at `State.fs` points to the case's place, and the check calls it a symbol F# made.

## What I did not check

- **Ranges in the analysis are bytes.** I sliced names from the files as bytes; one mis-sliced name, an early slip, is fixed in `analyse.out`.
- **The 46 signature parameters with no implementation-side link** are not broken down.
- **Records from the perturbed copies** (temporary files) are left out by path.
- **No renamed parameter in the corpus,** so the probe is the only evidence that F# links renamed parameters.
