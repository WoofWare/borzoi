# #2483: give no references list for a type whose name is left unresolved somewhere it can be used

**Commit:** `5a0ccfd25` on `claude/explicit-constructor-references-2483`, one commit on `origin/main` (`9c524b022`). This round answers Codex round 2, which reviewed the change as `4e730721f` (my `4f86a6da6`). Earlier rounds' reports are in this branch's history.

## What changed, as you asked

**Every exception is now decided by the node the name sits in,** in one function, `spelling_of`, from an identifier to `NamesSomethingElse` or `MayBeAUse`. The kinds it names:

| Node | What the name is |
|---|---|
| `VAR_TYPE`, `TYPAR_DECL`, `TYPAR_EXPR` | a type parameter, declared or used |
| `RECORD_FIELD_DECL`, `VAL_FIELD`, `ANON_RECD_TYPE_FIELD` | a field's declaration |
| `UNION_CASE`, `UNION_CASE_FIELD`, `ENUM_CASE` | a case's or a case field's declaration (an exception's too) |
| `VAL_SIG`, `AUTO_PROPERTY` | an abstract member's or a `member val`'s name |
| `ACTIVE_PAT_NAME` | an active pattern's case |
| `SIGNATURE_PARAMETER_TYPE` | a named argument in a function type (`abstract M: x: int -> int`) |
| `LONG_IDENT` in `MODULE_OR_NAMESPACE`, `NESTED_MODULE_DECL`, `MODULE_ABBREV_DECL` | a module's or namespace's header, or an abbreviation |
| `LONG_IDENT` in a `LONG_IDENT_PAT` that heads a `MEMBER_DEFN`'s binding or a `GET_SET_MEMBER` | a member's head: `member x.T`, `static member T`, `member this.T with get`, an interface's or object expression's member, an extension member |

Every other kind of node, including any added later, answers `MayBeAUse`, so a gap costs a list and never skips a use. The `'`/`^` neighbour check and `declares_another_name` are gone.

1. **`.[^T(1).N]`**: the `T` sits in an `IDENT_EXPR` in an `APP_EXPR`, not in a type parameter's node, so it's counted and the list is refused. `handlers_references::a_constructor_call_in_an_index_from_the_end_gives_no_list`.
2. **`T.invariant`**: a path is now looked up from its head to each of its segments. If the analyzer recorded any of those as a value, no segment of the path is the type (those up to it are modules, those after it members). This replaces the "before a value" neighbour check. `a_module_named_like_the_type_keeps_its_list` has the corpus's shape: a namespace, the type, a `[<RequireQualifiedAccess>]` module of its name, and `T.invariant 1` in a later file.
3. **`member _.T = 1`**: a member's head names something else. `a_member_named_like_the_type_keeps_its_list` has `member _.T`, `static member T`, `abstract T`, `member val T`, and `u.T` on a value.
4. **The exhaustive test** now counts a refused type as a `refused type`, apart from a listed `type`. So each fixture says which of its types are refused and which are listed. A new fixture, "a type listed across files" (a class in a namespace, annotated and constructed in its file, annotated in the next), requires its type to be listed. The test of answers recorded before #1474 skips that fixture by name, since it has no recorded answers, and checks that the name exists and has none.

**The one remaining neighbour check** is "after a value" (`t.Status`): a name after a dot whose other side the analyzer resolved to a value is a member or a field. It reads the analyzer's answer for the token before the dot. I kept it because nothing in a type's position can follow a value and a dot, and dropping it refuses every type that shares a name with a property used on a value. If you'd rather it went too, it's one line.

## The table of node kinds

`handlers::references::tests::a_name_is_judged_by_the_node_that_holds_it` has one row for each kind of node that holds an identifier in an implementation file. I found them with a census of every identifier's parent (and a `LONG_IDENT`'s holder) over the corpus and FCS's own `src` and `tests`, 5,794 files. Each row gives a snippet, which `X` in it to look at, the node and holder it must sit in, and the answer. The test checks the node and holder, so a row can't quietly test something else. There are 56 rows: 25 that name something else and 31 that may be uses, including a `let`'s head (left to the resolver, which records it), `open type X`, a type extension's `type X with`, an attribute, a measure, `new() as X` and the other self-identifiers.

## Mutations, each restored

| Mutation | Caught by |
|---|---|
| Type parameters' nodes answer `MayBeAUse` | `a_type_parameter_named_like_the_type_keeps_its_list`, the table |
| A member's head answers `MayBeAUse` | `a_member_named_like_the_type_keeps_its_list`, the table |
| No path lookup | `a_module_named_like_the_type_keeps_its_list` |
| No "after a value" check | `a_member_named_like_the_type_keeps_its_list` (`u.T`) |
| The old `^` neighbour check added back | `a_constructor_call_in_an_index_from_the_end_gives_no_list` |
| Every recorded resolution counts as unresolved (every type refused) | `references_serve_the_served_target_at_every_cursor` |

## On the corpus

The regeneration removed 84 manifest lines and added none. Each place is probed three times (first, middle and last cursor), so that is 28 places. All 28 are types with a module of the same name, such as `type internal JoinCrate` and `module internal JoinCrate =` in WoofWare.Incremental's `Types.fs`, or `ResolvedTypeIdentity` and `EventDefn` in WoofWare.PawPrint.Domain. Round 1 counted the module's own name as an unresolved use of the type and refused. Round 2 reads that name as naming a module (finding 2). Each of the 28 now gives a list, and the gate finds 0 divergences, so FCS agrees with every one. Against `origin/main`, 291 places give no list where they gave one (round 1: 319), and nothing else moves.

## What I found on the way

**The analyzer resolves an earlier file's simple type name only in narrow conditions** (`resolve/types.rs`, the earlier-file lookup). The type must be declared directly in a namespace and used from the same namespace, and the referenced assemblies must provably have no module of that path. In probes with no referenced assemblies, every later-file use I tried was left unresolved: an annotation after `open A`, `A.T`, `new T(3)`, `typeof<T>`, in modules and in a namespace. So the check refuses those types. That's right, because their old lists left those uses out, but most cross-file types get no list until the resolver learns more. With a real `System.Runtime`, the new exhaustive fixture shows a namespace type does get its list across files.

## Checks

All of these ran on `5a0ccfd25` unless a row says otherwise.

| Check | Result |
|---|---|
| `cargo fmt --check` | pass |
| Workspace clippy, `-D warnings`, all targets, all features | pass |
| `cargo doc` for `borzoi`, `-D warnings`, private items | pass (on the commit before the rebase) |
| Lint job | pass (before the rebase) |
| `borzoi-corpus-diff` tests, ignored included | 106 + 74 + 6 pass (before the rebase) |
| `borzoi` tests | 1,267 unit + 836 integration + 6 + 3 doctests pass |
| The references groups, ignored included | 55 pass |
| Sweeps for `lsp` | 11 pass (before the rebase) |
| Corpus gate, exact manifest | 0 divergences; the manifest doesn't move |

The first full run failed two checks:
- Clippy rejected the table test's direct `parse`. It now has the `#[expect]` that the crate's `clippy.toml` asks a test fixture to have.
- `hover_served_exhaustive` failed: it reads the same fixtures, and the new fixture's `p: Point` reaches a hover case none reached before ("local", typed in its own file). I added that case to its list.

Between the full run and the push, `origin/main` moved by five commits (#2506, #2185, #2508, #2507, #2512). The rebase was clean. Fmt, clippy, the `borzoi` tests, the references groups and the gate were run again after it, as the table shows.

I didn't run codex.
