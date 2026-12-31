# #2208: check find-references' whole lists against F#, using F#'s own signature links

**Commit:** `7ef5d228e` on `claude/references-by-links-2208`, one commit on `origin/main` (`39acbb98b`). This round answers Codex round 4, which reviewed the same change as `801e5dced`. Earlier rounds' reports are in this branch's history.

The change adds a test gate and pinned answers, and makes `fcs-dump` print two more fields. It doesn't change what the server answers.

## What changed, as you asked

- **Type parameters:** we don't compare any type parameter in a file with a signature, whatever declares it. The reason reads `not compared: a type parameter in a file with a signature`.
  - One ordering choice: a type parameter declared only in the signature file keeps the more specific reason, `declared in a signature file only`. Without that, the fixture would never reach that reason, because every symbol declared only in its signature is a type parameter.
- **The data rule is gone,** with its name matching and its kinds.
- **The syntax check** for members' and constructors' arguments now also knows `ABSTRACT_SLOT` (an abstract member, whose named arguments another file can set) and the `MEMBER_SIG` inside it, a delegate's `DELEGATE_REPR` (`Invoke`'s arguments) and `EXTERN_DECL` (an extern is a method).
- **Fixture:**
  - the paired abstract member now renames its type parameter (`abstract Snap<'U>` in the `.fsi`, `abstract Snap<'V>` in the `.fs`);
  - a generic type, `Wrap<'A>`, is in both files;
  - the `let` function `ident<'T>` was already there.

## Why the list of syntax is complete

These are the places that declare a member's argument in an implementation file, going by `pars.fsy`'s `classDefnMember`, `objExprBindings`, `interfaceMember`, `tyconDefnOrSpfnSimpleRepr` (delegates) and `cPrototype` (externs). For each, the node our parser builds for it:

| Grammar | What it declares | Our node | Listed? |
|---|---|---|---|
| `memberCore` | a member, an override, a property's accessors | `MEMBER_DEFN`, `GET_SET_MEMBER`, `GET_SET_ACCESSOR` | yes |
| `interfaceMember … with` | an interface implementation's members | `MEMBER_DEFN` (in `INTERFACE_IMPL`) | yes |
| `objExprBindings` | an object expression's members | `MEMBER_DEFN` | yes |
| `NEW atomicPattern` | an extra constructor | `MEMBER_DEFN` (`parse_new_ctor_at`) | yes |
| the type's own pattern | a primary constructor | `IMPLICIT_CTOR` | yes |
| `abstractMemberFlags … COLON topType` | an abstract member's named arguments and type parameters | `ABSTRACT_SLOT` (and `MEMBER_SIG`) | **new** |
| `DELEGATE OF topType` | a delegate's `Invoke` arguments | `DELEGATE_REPR` | **new** |
| `cPrototype` | an extern's arguments | `EXTERN_DECL` | **new** |
| `autoPropsDefnDecl` | `member val`: no argument | `AUTO_PROPERTY` | not needed |
| `valDefnDecl` | `val` field: no argument | `VAL_FIELD` | not needed |
| `inheritsDefn` | `inherit B(args)`: expressions, not declarations | `INHERIT_MEMBER` | not needed |
| `classDefnBindings` | a class's `let`: not a member | `MEMBER_LET_BINDINGS` | stops the search |

The check walks up from the declaration and stops at the first expression, class `let` or module `let`, so a local inside a member's body isn't taken for an argument. Type parameters no longer depend on this list at all.

## Mutations, each restored

- Turning the type-parameter rule off fails the fixture.
- Removing `ABSTRACT_SLOT` fails the fixture too, but only because `'V`'s reason changes: the type-parameter rule still excludes it, and the fixture's abstract named argument `x` is already unclear. So no fixture list depends on `ABSTRACT_SLOT` alone.

## Corpus figures after round 5

0 divergences. Only whole-list lines move.

**Compared:**
- 6,108 lists match F#;
- 315 differ, at 2,440 places;
- 1,097 are declined.

**Not compared (1,582):**

| Reason | Symbols |
|---|---|
| its place holds records of more than one kind, or of a kind we don't compare | 358 |
| a member, constructor or property, or a parameter of one, in a file with a signature | 294 |
| declared only in a signature file | 260 |
| no record declares it | 252 |
| records of another symbol stand at one of its places | 207 |
| a type parameter in a file with a signature | 192 |
| a member with no uses, and another member has the same full name | 19 |

**Since round 2** (round 3's data rule is gone, so this compares the two syntax-based versions):
- 118 `same`, 62 declined and 12 differing lists are type parameters now not compared;
- 55 `same` and 2 declined, all on `abstract` lines, now fall under the syntax check.

**Since round 3:** the `let` function argument that round 3's name matching refused by coincidence (`Incremental.fs:53` `f`) is compared again.

## Checks

On `7ef5d228e`, all pass:
- `cargo fmt --check`;
- workspace clippy;
- `cargo doc -D warnings -p borzoi-corpus-diff`;
- CI's lint step;
- `cargo test -p borzoi-corpus-diff --features surface-reference -- --include-ignored …`: 111 + 75;
- the exact corpus gate, without updating the manifest: 0 divergences;
- `cargo test -p borzoi`: 1,262 + 823.

**A mistake of mine, which these checks rule out.** While I worked on #1474 in a second worktree, both worktrees shared one build directory. Cargo names a workspace's own crates by their path relative to the workspace root, so the two collide there, and one checkout can reuse the other's language-server build.

The first run of this round's suite showed it: the gate's tests failed to compile against #1474's server. So I cleared the gate's builds of `borzoi` and `borzoi-corpus-diff`, gave #1474 its own build directory, and reran everything above from scratch.

The exact corpus gate passing on that clean build shows that the pinned manifest is `main`'s server's. Round 3's figures may have been computed against the wrong build; this commit replaces them.

I didn't run codex. The trailers are unchanged.

