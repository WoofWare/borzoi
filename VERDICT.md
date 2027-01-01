**Verdict:** keep the rule and change the representation. I read code, F#'s source and pinned manifests; I ran nothing.

**One cause: yes.** The branch stores raw evidence (attribute spellings) and decides later, per head, per using file. Rounds 4 and 5 each moved that work. An attribute can only mean what its own file and earlier files allow, so the declaring file can decide once. `signature_contributions` already does this.

**One stored fact is unnecessary.** An attributed module or type inside a lent module makes it hold "any name". F# doesn't look there: `ResolveExprLongIdentInModuleOrNamespace` and its pattern twin read only direct values, cases, types and submodules. The branch's own manifests agree: `OpensItself/ArrayLength` and `AutoOpen/AutoOpen/Array.length` are FSharp.Core's in FCS, and we decline.

**Recommendation:** each file publishes `head → {any, names}`, only for lenders its own pass finds may open themselves. The project keeps one merged table, which lookups borrow: `any || names.contains(next)`, in this file's table, then the project's.

**Goes (roughly 100–130 of 381 added source lines):**
- `LentDecl`, stored spellings, `attributed`, `clone_for`, `lent`, and the `lent_answers` cache
- the spelling rule repeated in `lent_module_names`
- the per-module error search, which climbs from every error (possibly errors × height; unmeasured). Instead, any syntax error in a file makes the heads it lends `any`.

**Stays:**
- the three lookup checks
- collection from signature syntax
- `lent_by`'s direct-child collectors, `let_decl_names`, `type_case_names`. Don't substitute `declared_identifiers`: it reads parameters and whole subtrees, reopening round 2.

**Cost:** building and merging follow source size; each lookup is two borrowed probes.

**Users lose:** nothing in files that parse, compared with this branch; some `Array.length`-like answers should return. While a file that lends `List` has a syntax error, every `List.x` that could be a library's declines there and in later files. Declining on the head alone would be simpler still, but one helper in a lent `List` would lose all `List.*`, so I reject it.

**Is it "narrower"?** It deletes a wildcard and declines more in broken files, but the user-facing claim is unchanged. Whether that meets the restart rule is for you or the user.

**Tests:**
- **Right:** keep both FCS grids and the comparison of names with FCS. Make `Array.length` a must-answer in `OpensItself` and `AutoOpen/AutoOpen`. Add a broken lender file.
- **Linear:** one generator with counts for lenders, attributes per lender, lent modules, names per module, attributed children, nesting depth, uses and later files. Grow every single count and every pair eightfold; require work and retained bytes to grow in proportion to source bytes. Each scaling finding so far is one count or a pair. Use allocation counts, so Linux runs it, plus instructions on macOS. Compare with a twin whose lent heads are renamed, because main may have quadratic terms of its own. This replaces the ten hand-written shapes, none of which has several files.

**Could each finding recur?**

| Round | Finding | Under this design |
|---|---|---|
| 1 | parent classified per child | no |
| 1 | scan per lookup | no |
| 1 | private signature lender (wrong answer) | closed: signature syntax is still read |
| 2 | escaped names (wrong answer) | closed: collector kept |
| 2 | parameters counted as names | no |
| 2 | scaling shapes missed the check | only if the generator does; keep the "reaches the check" test |
| 2 | nested error rescans | no: one flag per file |
| 3 | undecoded alias (wrong answer) | closed: written spellings judged in the declaring file |
| 3 | unrelated nested attribute | impossible: wildcard gone |
| 3 | oracle skips missing modules | fixed; keep the assertion |
| 4 | rescan per use | impossible: no list of declarations |
| 4 | copied spellings | impossible: none stored |
| 5 | reclassified per head | impossible: decided once |
| 5 | names cloned per file | impossible: table borrowed |

I removed my `refs/tmp-2473` refs and changed nothing else.
