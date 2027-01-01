# 2502: withhold internal names (plan, before building)

Branch `claude/withhold-internal-names-2502`, cut from `origin/main`
1375e0e7a and pushed empty. The view stays on
`claude/parked-friends-see-internal-names-2502` (round 9's finding: the
`[<CompiledName("A")>]` extension beside an internal `A` under `--realsig-`).

## The claim

"If a library names the project in `InternalsVisibleTo`, and has something
that isn't public under a name that F# could look up there, that name gets
no answer at that place. Everything else is as on main."

- Nothing is shown and nothing raised: with the rule on, each answer is
  main's or none. A test holds that outright (every answer of the rule-on
  run equals the rule-off run's at the same place, or is a decline).
- A friend is a project whose evaluated assembly name a `Named` grant
  equals; a grant that can't be read counts as naming the project; an
  unknown project name counts as named by every grant.
- No library goes silent as a whole: the rule declines names, never a
  library, whatever its `[<CompiledName>]`s are.

## Is "the index has something there that the public view doesn't" the whole rule? **No.**

What the index (`ExistenceIndex` on main, #2592's values and cases, and
`LibraryNames::in_reach` on `claude/names-in-reach-1981`) gives:

| what F# could look up | in the index? | access known? |
|---|---|---|
| namespace, module, type, exception, abbreviation | yes (`PickledEntityRow`) | yes: `public`, and the enclosing rows |
| module value | name only (#2592 `values`) | **no** |
| union case | name only (#2592 `union_cases`) | **no** |
| member of a type (method, property, field, constructor, record field, case field) | **no** | — |
| extension member | no (names are in the public view's `extension_member_names`) | — |
| active pattern case | no (the function's name only) | — |

And `in_reach(name, reach)` answers for a name by itself or at the start of a
path, going by the file's `open`s; a later part of a dotted path needs the
holder's own contents (the `within` map is there, not exposed).

So the rule needs, beyond the index as it stands:
1. **Access for values and cases.** Either a `public` flag beside each name
   in #2592's lists (the pickle has it: `PickledVal.access`,
   `PickledUnionCase.access` and the representation's), or the difference
   with the public view (`Entity.members`' source names, `UnionCases::Known`),
   which is exact only where the public view is. I'd add the flag to the
   index: a few lines in #2592's reader, and a test row.
2. **Members of types, the common case of round 4's count.** The index has
   none. For the rule: per type row, the names of its members that aren't
   public (`names_of` over its member vals, plus its representation's fields
   that aren't), from the signature, as the view's marks had them. Withheld:
   a member lookup of such a name on that type (or any type of that library,
   if the receiver's type isn't known for certain). Without this, the two
   PawPrint.Test wrong answers still go (they're modules), but a public
   overload beside an internal one would keep a wrong answer.
3. **Extension members and active-pattern cases**, whose names aren't listed:
   withhold by the module's names of non-public extension vals and active
   patterns (their case names), also from the signature.
4. A non-F# library (C#) that grants the project: its metadata has every
   row's access (`assembly` = friend-visible), so the rule applies the same
   way from the metadata; F# also lets a friend see its private nested types,
   which only adds names to withhold.

## Measure

WoofWare.PawPrint.Test's 2 wrong answers (`UnaryConstIlOp`) go; no right
answer lost in PawPrint.Test, Expect.Test and the corpus (round 4's count: 0
of 3,085 and 22 type-member uses landed on an internal name; the module-level
uses that bind to internal things, 141 and 100, have no answer on main
either, so withholding costs nothing there).

## Where it stands on

The claim needs #2592 (values and cases) and `LibraryNames` (in reach), both
of #1981. I'd build on `claude/names-in-reach-1981`, adding (1)-(3) to the
index, once you confirm the wider rule.
