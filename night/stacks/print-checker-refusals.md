# Leave a program that only F#'s checker refuses to the compiler

Stack `print-checker-refusals`. Branch: `claude/night/print-checker-refusals`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Today the constructors in crates/print/src/tree.rs refuse about 35 kinds of tree because F#'s checker would refuse the program. They guess what names and attributes resolve to, so they are wrong both ways. F# reports nearly all of these programs as errors, so the tree need not. The plan pins what F# says of each case in a table, then deletes one family of refusals at a time, in one stack of 13 stages. Six test groups go (8,997 lines).

KEEP, because the text would not read back as the tree:
- ListComp::new on a body that is a literal's elements: `[a; b]` reads back as ListBody::Elements.
- AliasPat::new on a single name: `p as (x)` reads back as AsAlias::Var.
- ArrayRank::new outside 1 to 32: F#'s grammar has no such type.

KEEP, because F# can silently read another program:
- ModuleDecls::new and push on a value whose name starts `op_`: after `let op_Addition a b = a - b`, F# reads `1 + 2` as a call to it.
- Params::new on a name F# itself gives a parameter, narrowed to the spellings F# can make: `_arg1`, `unitVar0` and so on.

KEEP, because the printer has no accepted spelling for a program F# accepts:
- StmtExpr::new on `a = b` in a builder and on `e : t`. F# takes both bare after a binding; the printer writes parentheses, which F# refuses.

KEEP UNLESS A TEST SHOWS IT IS SAFE:
- LocalBindings::new on attributes. A `let` with attributes inside an attribute's argument is already known to be misread after `module`.

DELETE:
- Namespace::new: a value in a namespace.
- Sections::new: SectionsClash, SectionsMayClash.
- ModuleDecls: DuplicateValue, MayDuplicateValue, WildcardMayClaimValue, DuplicateEntity, MayDuplicateEntity, UnreadableName, and the parenthesised half of UnmodelledName.
- RecDecls::new: open order, abbreviation order, a mutable, a pattern.
- ModuleBindings::new and LocalBindings::new: an inline value, an inline mutable, a recursive mutable or pattern, one name twice in a group, and locally an access modifier.
- Binding::new: RenamesSeveralValues.
- TypeDefn::new, UnionCase::new, ExceptionDefn::new: all of their refusals.
- LinearPat::new, LetBang::new and the rest of Params::new: a name bound twice, or-pattern sides that bind different names.
- ExprArg::new: an argument that is no expression.
- The rest of StmtExpr::new: `if`, `match`, `let`, `try`, loops, a sequence and `( * )`.
- ListComp::new's second half: an `if` in a list before F# 4.7.
- AliasPat::new's walk of nested names.

Four deleted cases are not errors in F#'s checker; stage C2 lists them. Version gates and `let!` in a list are gates in the types, not constructor refusals, and stay.

**Watch out for:**

- In flight: PR 1789 (issue 1559), in the merge queue and already in the code I read (5475b5f90).
- In flight: Branches claude/print-typed-name-1560 and claude/print-copied-record-1567 (tip d8385afc5). Together with 1789 they change print.rs, crates/print/AGENTS.md, print_roundtrip/{check,check_level,lower,reach,typed}.rs, print_check_level_corpus.txt and print_roundtrip_corpus.txt. They do not touch tree.rs. Start this stack from that tip rebased on the queue. The branch still holds the unsquashed commits of 1789, so use `git rebase --onto 6d7b573a1 d4bfc13f9`.
- In flight: Issue 1570, the next in that session's list: it will change print.rs, and probably lower.rs, typed.rs and reach.rs.
- In flight: Issues 1745 to 1749, that session's tree forms: they will change tree.rs, generate.rs and perhaps names.rs. 1745 and 1746 add to the type definitions C6 edits.
- In flight: Issue 1755, the wire form: it should start after D1, or its table of refusals is written twice.
- Risk: I ran nothing. The three silent captures, and that each deleted rule is an error, are read from the F# checkout at 9cfa00a311 or from this repo's tests. That checkout is not the version of either oracle (43.13.101, and 43.12.204 below F# 8.0), and the rules from before F# 4.7 are gone from it, so for 4.6 only our tests speak. T1 checks all of it before anything is deleted.
- Risk: Files that collide with the source-generation session now: print.rs, crates/print/AGENTS.md, lower.rs, typed.rs, reach.rs, check_level.rs and the two corpus manifests. It also changes check.rs, which this plan leaves alone. tree.rs, generate.rs and perhaps names.rs collide once it starts issues 1745 to 1749. Its edits in lower.rs and typed.rs are in the expression code today, and most of this plan's are in declarations, bindings and patterns, so most conflicts should be small.
- Risk: The stages are one stack on one branch, not parallel work: nearly every C stage edits tree.rs, lower.rs, typed.rs and print_left_to_fcs.txt, and the test groups call each other's constructors.
- Risk: Where the reviewer was wrong or incomplete. (1) They said no test would catch the bad printing C7 caused; the check-level corpus sweep would, but only for a file that lowers whole. The fix is still right. (2) They gave one reason for keeping both `_argN` and `unitVarN`. Inside one parameter list a `unitVarN` clash is always the loud FS0038; its silent case is a `fun () -> …` in the body. (3) Keeping the two name checks means stack_bound.rs must stay, cut down, where the earlier plan deleted it and the review did not notice.
- Risk: Dropped from the earlier plan: refusing `_arg1` in every identifier (it would lose fields, labels and named arguments that print correctly), its test stage, and turning the wrapper types whose constructors no longer fail into plain data. The last changes no answer and rewrites the lines the other session edits most. Do it when that session has nothing open.
- Risk: File one new issue: a name F# makes or reads for itself (`_arg1`, `unitVar0`, `op_Addition`) silently captures a program's own use in places the tree does not refuse today, such as a local `let` and a clause.
- Risk: Three of the four recursive shapes C2 admits would give two types one compiled name if the attribute and suffix rules apply as I read them. The compiler's assembly writer fails on a duplicate type, so I expect a loud FS2014. No test here writes an assembly.
- Risk: The check-level comparison runs only at F# 11.0. At other versions a row FCS accepts is held to `no error` and to reading back as the tree, not to meaning the same.
- Risk: Files that now lower whole join the check-level sweep and are checked by FCS for the first time. One may get no answer in time (issues 1631, 1703 and 1713 are known cases).
- Risk: T3 changes what the typed generator draws, so reach's pinned census may move. A pin that moves to `undrawn` is lost coverage: change the weights, don't re-pin it. Its rule of distinct names also stops the generator drawing a type beside a module of its name, or `T` beside `T<'a>`, so T1 needs a row for each.
- Risk: The gates in the types stay, including ones only the checker enforces, such as `return` in a list. They read only the tree's own type, a table holds them to FCS, and one guards a silent case: issue 1023 records FCS accepting `[ let! x = v in yield e ]` with no error.
- Risk: names.rs has checker-only refusals of its own that this plan leaves: characters F# refuses in an entity's name (FS0883), and a lower-case union case or exception (FS0053). Issue 1780 asks only about tree.rs. File an issue for them.
- Risk: Issue 1742's second aim says a tree F# would refuse cannot be built where the types can say so. That text must change to match D1, and it is on GitHub, so the maintainer has to edit it.
- Risk: The six deleted test groups also hold facts about FCS that nothing else records, such as how it folds namespace sections. They stay in git history. T1 keeps one row per cause, not the whole tables.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. print tests: a table of what F# says of each program the tree refuses

Stage T1 of the plan for issue [1780](https://github.com/WoofWare/borzoi/issues/1780). Size L; tests only, pinning what we answer today.

**Claim.** For a closed table of F# texts, a new manifest pins these facts at every language version: whether FCS parses the text; the error codes its checker gives; whether our lowering builds or declines it; and, where it builds, the codes of the printing. The codes of the text and of the printing are pinned apart. The test requires only that both are refused or both accepted, and at F# 11.0, where both are accepted, that the check-level comparison is `same` or pinned.

**First test.** New group print_roundtrip::left_to_fcs. Smallest row: `let x = 1` then `let x = 2`. Today the lowering declines it as `module: a value declared twice`; FCS gives FS0037 at every version (print_roundtrip::duplicates already holds this). Second row: `let [<Literal>] (x, y) = (1, 2)`. Today the tree builds it; issue 1550 records FS0267 and FS0837. Split the group in two: a pure Rust test for our column (parse_with_options, normalise_parse, lower_file_strict) and an FCS test for the rest (check::check_standalone_errors, super::fcs_record_at, check_level::check and compare), so later stages can iterate on the first alone.

**Done when.** There is a row for each cause, not each constructor:
- each variant of DeclRefusal (an exhaustive match names its row) and, for UnmodelledName, one `op_` name and one parenthesised name;
- each variant of PatRefusal at LinearPat, LetBang and Params;
- each arm of LetBindings::admitted_anywhere and rec_group_admits, and a local access modifier and attribute;
- each form of needs_parentheses, first and after a `let`, in a builder and in a list;
- each of the seven pattern forms reads_as_expression refuses;
- both halves of is_literal_shaped, and each reason AliasPat::new and ArrayRank::new refuse;
- every witness quoted in issues 1434, 1435, 1445, 1449, 1457, 1463, 1550, 1551, 1553, 1554, 1615, 1646, 1648, 1658 and 1675.
The four shapes of duplicates.rs::over_refused that FCS's checker accepts (listed in C2) are pinned as accepted at 4.6, 7.0, 8.0 and 11.0 where they are.
Each silent case is a pair of texts, one with the captured name and one with a fresh name, typed so that F#'s answer differs:
- `let g a (Some (_arg1 : int option)) (Some (y : string)) = y` (from the compiler's source, FS0001; clean with a fresh name);
- `let f (unitVar0 : int) = (fun () -> (unitVar0 : int))` (the same);
- `let op_Addition (a : int) (b : int) = "s"` then `let y : string = 1 + 2` (accepted; FS0001 with a fresh name).
I read these three from source and did not run them. If a pair shows no capture, the stage that keeps that refusal (C2 or C5) deletes it instead.
Any row FCS does not parse, or whose printing it reads differently, is listed in the commit message, and its refusal stays. No product file changes, and the two corpus manifests are byte-identical.

**Files.** `crates/cst/tests/all/print_roundtrip/left_to_fcs.rs (new)`, `crates/cst/tests/all/print_roundtrip/mod.rs`, `crates/cst/tests/manifests/print_left_to_fcs.txt (new)`, `.gitattributes`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `docs/continuous-measurements.md`, `crates/print/AGENTS.md`

**Suites.** borzoi-cst (--test all print_roundtrip::), borzoi-oracle-harness (boundaries table)

## 2. print tests: the check-level sweep pins a file the oracle refuses instead of panicking

Stage T2 of the plan for issue [1780](https://github.com/WoofWare/borzoi/issues/1780). Size M; tests only, pinning what we answer today.

**Claim.** check_level::check answers a new variant, Check::Unanswered, for exactly one oracle answer: the documented check-currencies refusal of a text that declares an instance member compiled as static with two parameters in a group. The corpus sweep gives such a file its own named line. Any other BatchError still panics.

**First test.** In print_roundtrip::check_level: check a union `A | B of string` marked `[<CompilationRepresentation(CompilationRepresentationFlags.UseNullAsTrueValue)>]`. Today check() panics with `no check-currencies record`. The oracle answers a BatchError naming the generated Equals member (issue 1435's comment quotes it). The test wants Check::Unanswered holding that text.

**Done when.** The new test passes, an unknown BatchError still panics (a test holds it), and print_check_level_corpus.txt is byte-identical. unit_parameter.rs, prefix_operators.rs and symbols.rs match Check exhaustively, so each needs an arm. This must land before C2: with UnreadableName gone, TypeWithNullAsRepresentationValue.fsx (kept=8 dropped=1 today) should lower whole and reach this answer.

**Files.** `crates/cst/tests/all/print_roundtrip/check_level.rs`, `crates/cst/tests/all/print_roundtrip/corpus.rs`, `crates/cst/tests/all/print_roundtrip/check_refusal.rs`, `crates/cst/tests/all/print_roundtrip/symbols.rs`, `crates/cst/tests/all/print_roundtrip/unit_parameter.rs`, `crates/cst/tests/all/print_roundtrip/prefix_operators.rs`, `docs/continuous-measurements.md`, `crates/print/AGENTS.md`

**Suites.** borzoi-cst (--test all print_roundtrip::), tools/ci/corpus-sweeps.sh print-roundtrip

## 3. print tests: the typed generator draws only programs that check, by rules of its own

Stage T3 of the plan for issue [1780](https://github.com/WoofWare/borzoi/issues/1780). Size L; tests only, pinning what we answer today.

**Claim.** Every tree print_roundtrip::typed draws is admitted by rules written in typed.rs. No constructor's refusal filters a draw, except ListComp::new on a literal's elements and AliasPat::new on a single name.

**First test.** In print_roundtrip::typed, pure Rust: a rule `declares_apart` must reject the list `let x = 1`, `let x = 2`. No such rule exists today: the list goes to ModuleDecls, which refuses it. FCS gives FS0037. Then turn each `.ok()` on a constructor into `.expect("the generator's own rule")`; any draw that still relied on a refusal panics and names itself.

**Done when.** The rules are:
- value names distinct in a list, and entity names distinct;
- binders distinct across a pattern, a parameter list, and a let! with its and!s (this absorbs upper_once), and or-pattern sides that bind the same names;
- CompiledName drawn only from names no binder has, and never on a pattern of two binders;
- let groups free of the shapes behind FS0829, FS0832, FS0874, FS3521, FS0646 and FS0824;
- type parameters distinct, declared and used;
- field and case names distinct and clear of the ones F# generates;
- no expression statement that needs parentheses in a builder, or in a list before F# 4.7.
every_typed_file_checks passes at all versions. If a reach census pin moves because the draws moved, the commit says which, and no class of argument or spelling becomes undrawn.

**Files.** `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/cst/tests/all/print_roundtrip/reach.rs`

**Deletes.**

- the draws that exist only to be refused: field_type's `refused` alternatives, and `Tags`, `IsT` and `IsQ` in TYPE_NAMES

**Suites.** borzoi-cst (--test all print_roundtrip::typed:: and print_roundtrip::reach::)

## 4. print: leave clashing namespace sections to the compiler

Stage C1 of the plan for issue [1780](https://github.com/WoofWare/borzoi/issues/1780). Size XL; changes behaviour.

**Claim.** The tree holds any non-empty list of namespace sections. FCS reports each clash between them as FS0037, FS0247 to FS0250 or FS3889.

**First test.** The rows of print_roundtrip::left_to_fcs for sections. Smallest over-refusal, from issue 1675: `namespace global` with `type X = | A`, then `namespace global` with `[<CompiledName "X">] type Z = | A`. Today the lowering declines it as `namespace: sections that may clash`; FCS accepts it. Smallest loud row: two sections `namespace A`, each with `type X = | C`, which FCS refuses with FS0249.

**Done when.** Sections::new cannot fail. Only this stage's rows of print_left_to_fcs.txt move, each from declined to built, with FCS's codes unchanged or the comparison `same`. The generated round trip passes at every version. In this and every later stage, grep crates/print and print_roundtrip for the constructor before starting, and run clippy on both crates, because helpers go unused when a group is deleted.

**Files.** `crates/print/src/tree.rs`, `crates/print/tests/all/main.rs`, `crates/print/tests/all/section_depth.rs`, `crates/cst/tests/all/print_roundtrip/mod.rs`, `crates/cst/tests/all/print_roundtrip/generate.rs`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/cst/tests/manifests/print_left_to_fcs.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `crates/print/AGENTS.md`

**Deletes.**

- FileScope, NamespaceScope, Clash, note_clash
- DeclRefusal::SectionsClash and SectionsMayClash
- crates/print/tests/all/section_depth.rs
- crates/cst/tests/all/print_roundtrip/sections.rs (1,933 lines)

**Settles.** [1675](https://github.com/WoofWare/borzoi/issues/1675)

**Suites.** borzoi-print, borzoi-cst (--test all print_roundtrip::), tools/ci/corpus-sweeps.sh print-roundtrip

## 5. print: leave names declared twice in a list to the compiler

Stage C2 of the plan for issue [1780](https://github.com/WoofWare/borzoi/issues/1780). Size XL; changes behaviour.

**Claim.** ModuleDecls refuses one thing: a value whose name starts `op_`, which F# may read as an operator. It holds any other list, whatever names or attributes it carries. FCS reports each clash as FS0037, except four shapes in a recursive group that its checker accepts: a module and an exception of one name in a recursive module; `type XException` before `exception X`; `module XModule` beside a ModuleSuffix `module X`; and, below F# 8.0, two modules of one name.

**First test.** The rows of print_roundtrip::left_to_fcs for lists. Smallest over-refusal: `let [<System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)>] f x = x`. Today it is declined as `module: an attribute that may rename what it marks`; FCS accepts it. Smallest loud row: `let x = 1` then `let get_x _ = 1`, FS0037. The row that must not move: `let op_Addition a b = a - b` stays declined.

**Done when.** ModuleDecls::new and push refuse only a value, bound by name or in a pattern, whose name starts `op_`, and the documentation gives T1's silent pair as the reason. Pat::names stays, for this check and for Params. stack_bound gains a site for it: a pattern `let` whose innermost name is `op_Addition`. Only this stage's rows move in print_left_to_fcs.txt. AGENTS.md names the four accepted shapes and says no test writes an assembly for them. In print_roundtrip_corpus.txt every moved line gains kept declarations and none loses any. Issue 1435 counts 132 declarations lost to UnreadableName, so expect about that many back. Every new line of print_check_level_corpus.txt is `same`, T2's oracle-refused line, or explained in the commit message.

**Files.** `crates/print/src/tree.rs`, `crates/print/src/print.rs (its unit tests)`, `crates/print/tests/all/stack_bound.rs`, `crates/cst/tests/all/print_roundtrip/mod.rs`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/generate.rs`, `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/cst/tests/all/print_roundtrip/compiled_name.rs (if it uses a deleted constant; C3 deletes it)`, `crates/cst/tests/manifests/print_left_to_fcs.txt`, `crates/cst/tests/manifests/print_roundtrip_corpus.txt`, `crates/cst/tests/manifests/print_check_level_corpus.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `crates/print/AGENTS.md`

**Deletes.**

- Claims, Sure, ValueClaims, EntityClaims, TypeNames, module_names, raise
- Spelling, spelling, value_spelling, ModuleDecl::claims, Binding::claims, plain_type_names
- every DeclRefusal variant of ModuleDecls but UnmodelledName, which narrows to names starting `op_`
- crates/cst/tests/all/print_roundtrip/duplicates.rs (1,672 lines) and compiled_name_wildcard.rs (871 lines)
- in lower.rs: MAY_DUPLICATE_VALUE, WILDCARD_MAY_CLAIM_VALUE, and decls_lossy's attempt at the whole list. The loop that pushes one declaration at a time stays: each refusal is now the declaration's own

**Settles.** [1435](https://github.com/WoofWare/borzoi/issues/1435), [1658](https://github.com/WoofWare/borzoi/issues/1658)

**Suites.** borzoi-print, borzoi-cst (--test all print_roundtrip::), tools/ci/corpus-sweeps.sh print-roundtrip

## 6. print: leave CompiledName on several values to the compiler

Stage C3 of the plan for issue [1780](https://github.com/WoofWare/borzoi/issues/1780). Size L; changes behaviour.

**Claim.** A Binding holds any attributes on any head. FCS reports CompiledName on a pattern of several values as FS0755 at F# 8.0 and later. Below 8.0 the check oracle accepts it, and the tree admits it too.

**First test.** The rows of print_roundtrip::left_to_fcs for bindings. Smallest over-refusal: `let [<System.Obsolete("m")>] (x, y) = (1, 2)`. Today it is declined as `let: an attribute that may be CompiledName on a pattern of several values`; FCS accepts it at every version (issue 1553).

**Done when.** Binding::new cannot fail. Only this stage's rows move. The row `let [<CompiledName("Q")>] (x, y) = (1, 2)` is built at every version, FS0755 from 8.0 and accepted below. A note says the compiler of that era fails later with FS2014, which issue 1554 probed by hand.

**Files.** `crates/print/src/tree.rs`, `crates/print/src/print.rs (its unit tests)`, `crates/print/tests/all/stack_bound.rs`, `crates/cst/tests/all/print_roundtrip/mod.rs`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/generate.rs`, `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/cst/tests/manifests/print_left_to_fcs.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `crates/print/AGENTS.md`

**Deletes.**

- may_bind_several, may_be_compiled_name, attribute_names, renaming_args, Counted::MayBeBound
- DeclRefusal::RenamesSeveralValues
- crates/cst/tests/all/print_roundtrip/compiled_name.rs (668 lines)
- stack_bound's Binding site

**Settles.** [1553](https://github.com/WoofWare/borzoi/issues/1553), [1554](https://github.com/WoofWare/borzoi/issues/1554)

**Suites.** borzoi-print, borzoi-cst (--test all print_roundtrip::), tools/ci/corpus-sweeps.sh print-roundtrip

## 7. print: a constructor pattern does not say how F# reads its arguments

Stage C4 of the plan for issue [1780](https://github.com/WoofWare/borzoi/issues/1780). Size XL; changes behaviour.

**Claim.** Pat::Ctor holds any pattern as any argument. Its documentation says that whether F# reads an argument as a pattern or as an expression is name resolution's business, as it already says of a single name. FCS refuses an argument with no reading as an expression: FS0723 for an active pattern, another error for any other head.

**First test.** The rows of print_roundtrip::left_to_fcs for arguments. Smallest refused text: with `let (|Ap|) (e: 'a) (v: 'b) = v` in scope, `match 1 with Ap _ z -> z`. Today it is declined as `pat: an argument before the last that is no expression`; FCS gives FS0723. Beside it, the six cells of issue 1615, which the tree already builds.

**Done when.** ExprArg::new cannot fail. Only this stage's rows move. Issue 1615's cells (`Eq { a = x; b = y }`, `Part _`, `nameof _` refused with FS0723; `One { a = x; b = y }`, `One _`, `Ap _` accepted) are rows whose printing gets the same answer as the text. binds_once filters by its own `is_expression`, so that its alphabets do not change before C5 deletes it.

**Files.** `crates/print/src/tree.rs`, `crates/print/tests/all/stack_bound.rs`, `crates/cst/tests/all/print_roundtrip/mod.rs`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/generate.rs`, `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/cst/tests/all/print_roundtrip/reach.rs`, `crates/cst/tests/all/print_roundtrip/binds_once.rs`, `crates/cst/tests/manifests/print_left_to_fcs.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `crates/print/AGENTS.md`

**Deletes.**

- reads_as_expression
- NOT_AN_EXPRESSION in lower.rs
- crates/cst/tests/all/print_roundtrip/expr_args.rs (1,600 lines)

**Settles.** [1615](https://github.com/WoofWare/borzoi/issues/1615)

**Suites.** borzoi-print, borzoi-cst (--test all print_roundtrip::), tools/ci/corpus-sweeps.sh print-roundtrip

## 8. print: leave a name bound twice to the compiler

Stage C5 of the plan for issue [1780](https://github.com/WoofWare/borzoi/issues/1780). Size XL; changes behaviour.

**Claim.** LinearPat and LetBang hold any patterns. Params refuses one thing: a name F# can give a parameter it makes, `_arg` and a number from 1, or `unitVar` and a number, neither with a leading zero. FCS reports a name bound twice as FS0038 and or-pattern sides that bind different names as FS0018.

**First test.** The rows of print_roundtrip::left_to_fcs for patterns. Smallest over-refusal: `let g ((x | x), x) = 0`. Today it is declined as `a pattern binding a name twice`; FCS accepts it (issue 1445). Also `(Eq x, x)` with a partial active pattern Eq that returns `unit option` (issue 1449) and `function (零, 零) -> 0 | _ -> 1` with a union case `零` (issue 1457). Smallest loud row: `let g (x, x) = 0`, FS0038. For the half that stays, a unit test in the print crate: Params::new refuses `_arg1`, `_arg10`, `unitVar0` and `unitVar10`, and takes `_arg`, `_arg0`, `_arg01`, `unitVar`, `unitVar00` and `unitVar01`. Today it refuses `_arg0`, `_arg01`, `unitVar00` and `unitVar01` too.

**Done when.** LinearPat::new and LetBang::new cannot fail. Params::new's documentation gives T1's two silent pairs: `_argN` can capture between the parameters of one list, and `unitVarN` in a `fun () -> …` inside the body. stack_bound's parameter sites nest `_arg1` in place of `(x, x)`, and pass in a debug and a release build. Only this stage's rows move. In print_roundtrip_corpus.txt the two declarations of src/Compiler/Checking/AugmentWithHashCompare.fs that issue 1449 names come back (kept=124 dropped=2 becomes kept=126 dropped=0), and no line loses a declaration. typed.rs's own reference binds_at still grades every drawn pattern, now against T3's rule.

**Files.** `crates/print/src/tree.rs`, `crates/print/src/print.rs (its unit tests)`, `crates/print/tests/all/stack_bound.rs`, `crates/cst/tests/all/print_roundtrip/mod.rs`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/generate.rs`, `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/cst/tests/all/print_roundtrip/gates.rs`, `crates/cst/tests/all/print_roundtrip/statements.rs`, `crates/cst/tests/manifests/print_left_to_fcs.txt`, `crates/cst/tests/manifests/print_roundtrip_corpus.txt`, `crates/cst/tests/manifests/print_check_level_corpus.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `crates/print/AGENTS.md`

**Deletes.**

- Bound, Counted, BoundStep, bound, bound_apart, queue_apart, disjoint_union, PatRefusal
- all of params_refusal but the check of generated spellings
- BOUND_TWICE, SIDES_BIND_DIFFERENTLY and pat_refused in lower.rs
- stack_bound's LinearPat and LetBang sites. The file stays: Params and ModuleDecls still walk a pattern's names
- crates/cst/tests/all/print_roundtrip/binds_once.rs (2,253 lines)

**Settles.** [1445](https://github.com/WoofWare/borzoi/issues/1445), [1449](https://github.com/WoofWare/borzoi/issues/1449), [1457](https://github.com/WoofWare/borzoi/issues/1457)

**Suites.** borzoi-print (stack_bound in both builds), borzoi-cst (--test all print_roundtrip::), tools/ci/corpus-sweeps.sh print-roundtrip

## 9. print: leave a type definition's names and types to the compiler

Stage C6 of the plan for issue [1780](https://github.com/WoofWare/borzoi/issues/1780). Size L; changes behaviour.

**Claim.** TypeDefn, UnionCase and ExceptionDefn hold any fields, cases, type parameters and types. FCS reports each mistake the constructors looked for: FS0023, FS0035, FS0037, FS0039, FS0438, FS0715, FS1219 or FS3176.

**First test.** The rows of print_roundtrip::left_to_fcs for types. Smallest: `type T<'a> = int`. Today it is declined as `type: an abbreviation's unused type parameter`; FCS gives FS0035, raised as an error in CheckDeclarations.fs.

**Done when.** The three constructors cannot fail. Only this stage's rows move. The generated round trip passes at every version with `_`, undeclared and repeated type parameters drawn in definitions, which it has never graded there. If a drawn definition does not parse back, that refusal stays and its documentation names the failed parse.

**Files.** `crates/print/src/tree.rs`, `crates/print/src/names.rs`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/generate.rs`, `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/cst/tests/all/print_roundtrip/names.rs`, `crates/cst/tests/manifests/print_left_to_fcs.txt`, `crates/cst/tests/manifests/print_roundtrip_corpus.txt`, `crates/cst/tests/manifests/print_check_level_corpus.txt`, `crates/print/AGENTS.md`

**Deletes.**

- check_fields, first_duplicate, TypeRepr::typars, Type::has_anon, Type::typars, UnionCaseName::tester
- the DeclRefusal variants of the three constructors
- union_testers_are_refused_exactly in typed.rs: its pairs become rows of print_left_to_fcs.txt at 8.0 and 9.0

**Suites.** borzoi-print, borzoi-cst (--test all print_roundtrip::), tools/ci/corpus-sweeps.sh print-roundtrip

## 10. print: leave a control construct in parentheses to the compiler

Stage C7 of the plan for issue [1780](https://github.com/WoofWare/borzoi/issues/1780). Size M; changes behaviour.

**Claim.** StmtExpr::new refuses only `a = b` in a builder and `e : t`, and only where the context refuses parentheses, as it does today. It takes every other expression: `if`, `match`, `let`, `try`, a loop, a sequence and `( * )`. ListComp::new refuses only a body that reads back as a literal's elements. FCS refuses the rest: FS0792 for a parenthesised statement in a builder; before F# 4.7, FS0793 for one in a list and FS0035 for an `if` among a list's elements.

**First test.** Unit test in crates/print/src/print.rs, beside the one that asserts the refusal today: StmtExpr::<InBuilder>::new of `if c then a else b`. Today it is an error. FCS gives FS0792 for the printed `builder { (if (c) then (a) else (b)) }` (CheckComputationExpressions.fs raises it for every SynExpr.Paren statement). The same test holds that `a = b` and `e : t` are still refused.

**Done when.** The row `builder { let k = a`, then `k = b }` stays declined beside FCS accepting it, and so does its `k : T` twin. StmtExpr::new's documentation says why: F# takes the two bare after a binding and refuses the parentheses the printer writes (issue 1023, item 3). Context::ParenExpr, the ImplicitYield gate and needs_parentheses stay: the kept refusal and the printer read them. statements.rs leaves out, by a rule of its own, the F# 4.6 list bodies made only of expressions and `if`s that yield nothing; some become rows, still refused by FCS. The generated round trip passes at every version.

**Files.** `crates/print/src/tree.rs`, `crates/print/src/print.rs (its unit tests)`, `crates/print/Cargo.toml`, `crates/cst/Cargo.toml`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/generate.rs`, `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/cst/tests/all/print_roundtrip/statements.rs`, `crates/cst/tests/all/print_roundtrip/gates.rs`, `crates/cst/tests/all/print_roundtrip/reach.rs`, `crates/cst/tests/all/print_roundtrip/prefix_operators.rs`, `crates/cst/tests/manifests/print_left_to_fcs.txt`, `crates/cst/tests/manifests/print_roundtrip_corpus.txt`, `crates/cst/tests/manifests/print_check_level_corpus.txt`, `crates/print/AGENTS.md`

**Deletes.**

- yield_free, yield_free_stmt, and the `if` half of is_literal_shaped
- StmtExpr::new's refusal of every form but the two
- ListComp::unchecked and the test-support feature, if nothing else uses them

**Suites.** borzoi-print, borzoi-cst (--test all print_roundtrip::), tools/ci/corpus-sweeps.sh print-roundtrip

## 11. print: leave a let group's modifiers and a recursive group's order to the compiler

Stage C8 of the plan for issue [1780](https://github.com/WoofWare/borzoi/issues/1780). Size L; changes behaviour.

**Claim.** RecDecls, ModuleBindings and Namespace hold any declarations or bindings, and LocalBindings any bindings, except that it goes on refusing attributes if the table below finds a failed parse. FCS reports each mistake the constructors looked for: FS0037, FS0201, FS0646, FS0824, FS0829, FS0832, FS0873, FS0874, FS3200, FS3201 or FS3521.

**First test.** First the attribute table, a closed round-trip test in print_roundtrip::names or statements, at every version. For each place an attribute list prints (`let`, `let rec`, `and`, `type`, a type's `and`, a nested module, a file's module, and a local `let` in an expression, a builder and a list), the attribute's argument holds `let [<B>] y = a in y`. Today no such tree can be built. print.rs::attribute_line records that FCS misreads the shape after the `module` keyword, which is why a module's attributes print on a line of their own. Then the rows of left_to_fcs for groups. Smallest: `let g () = (let private x = 1 in x)`, declined today as `local binding: a group F# refuses in an expression`; FCS gives FS0646.

**Done when.** If any cell of the attribute table fails, LocalBindings::new keeps refusing attributes and its documentation names the failed parse; otherwise it cannot fail. The other three constructors cannot fail. The generated round trip also passes once with BORZOI_PRINT_CASES=4096, because the default 32 files a version would rarely draw the nested shape. Only this stage's rows move. The lowering still declines two texts F# refuses whose printing F# would accept, because the printer writes them bare: `(())` or `do (())` in a namespace, and `let rec (_) = ...`. Each has a row. `let rec null = null` is FS0873 as written and FS3521 as printed, and its row pins both. No corpus line loses a declaration.

**Files.** `crates/print/src/tree.rs`, `crates/print/src/print.rs (its unit tests)`, `crates/print/tests/all/stack_bound.rs`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/generate.rs`, `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/cst/tests/all/print_roundtrip/reach.rs`, `crates/cst/tests/all/print_roundtrip/statements.rs`, `crates/cst/tests/all/print_roundtrip/names.rs`, `crates/cst/tests/all/print_roundtrip/gates.rs`, `crates/cst/tests/manifests/print_left_to_fcs.txt`, `crates/cst/tests/manifests/print_roundtrip_corpus.txt`, `crates/cst/tests/manifests/print_check_level_corpus.txt`, `crates/print/AGENTS.md`

**Deletes.**

- names_one_twice, admitted_anywhere, rec_group_admits, ModuleDecl::is_namespace_value
- DeclRefusal::ValueInNamespace. DeclRefusal then has one variant, so ModuleDecls names its refusal directly
- rec_rank_after in lower.rs, and namespace_takes but for the case below
- namespace_values_are_refused_exactly in typed.rs: its kinds become rows of print_left_to_fcs.txt

**Suites.** borzoi-print, borzoi-cst (--test all print_roundtrip::), tools/ci/corpus-sweeps.sh print-roundtrip

## 12. print: an alias pattern refuses only the name that reads back as a variable

Stage C9 of the plan for issue [1780](https://github.com/WoofWare/borzoi/issues/1780). Size M; changes behaviour.

**Claim.** AliasPat::new refuses a pattern exactly when it is a single name that does not start with a capital every Unicode version agrees on. It does not look inside any other pattern, so it needs no stack for the pattern's depth.

**First test.** Pure Rust, in crates/print/src/tree.rs: AliasPat::new of the annotated pattern ``(``|A|_|`` : int)`` must be Ok. Today it hands the pattern back. FCS parses the text and its checker gives FS1209, raised as an error in TypedTreeOps.Transforms.fs. AliasPat::new of the bare name `x` must still be refused: `_ as (x)` lowers to AsAlias::Var.

**Done when.** The row for the bare name shows the text lowering to the variable, which is the reason the refusal's documentation gives. every_admitted_alias_checks no longer expects FCS to accept an active pattern's spelling inside an alias, and leaves out of its annotated candidates the initials on which our parser and FCS disagree, citing issue 1053. No walk over the pattern is left, which answers issue 1552 by another route.

**Files.** `crates/print/src/tree.rs`, `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/manifests/print_left_to_fcs.txt`, `crates/print/AGENTS.md`

**Deletes.**

- Pat::holds_unsure_name

**Settles.** [1552](https://github.com/WoofWare/borzoi/issues/1552)

**Suites.** borzoi-print, borzoi-cst (--test all print_roundtrip::)

## 13. print: state the contract, and hold tree.rs to the refusals it names

Stage D1 of the plan for issue [1780](https://github.com/WoofWare/borzoi/issues/1780). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** Each refusal left in tree.rs names what it prevents: a text that does not read back as the tree, a program F# silently reads as another, or, for StmtExpr alone, a program F# accepts that the printer would write in a form F# refuses. A test holds the list of functions that can refuse.

**First test.** New group refusals in crates/print/tests/all, pure Rust: read src/tree.rs and collect every public function that returns a Result, or an Option of its own type. The set must equal ListComp::new, AliasPat::new, ArrayRank::new, ModuleDecls::new, ModuleDecls::push, Params::new and StmtExpr::new, plus LocalBindings::new if C8's attribute table failed. If T1 or a C stage found another refusal that must stay, add its name with its reason. Never delete a refusal to match the list.

**Done when.** AGENTS.md states the contract in one place: what F# refuses with an error is the compiler's to report. It gives issues 1550, 1551, 1646 and 1648 as examples, each with its row in print_left_to_fcs.txt showing that the text and the printing are both refused. lib.rs no longer says that where the checker refuses what parses, the types refuse it too. Gates in the types are described as gates, not refusals. rustdoc with -D warnings finds no broken link. Both corpus manifests are byte-identical.

**Files.** `crates/print/AGENTS.md`, `crates/print/src/lib.rs`, `crates/print/src/tree.rs (comments)`, `crates/print/src/names.rs (comments)`, `crates/print/tests/all/refusals.rs (new)`, `crates/print/tests/all/main.rs`, `crates/cst/tests/all/print_roundtrip/mod.rs (comments)`

**Settles.** [1550](https://github.com/WoofWare/borzoi/issues/1550), [1551](https://github.com/WoofWare/borzoi/issues/1551), [1646](https://github.com/WoofWare/borzoi/issues/1646), [1648](https://github.com/WoofWare/borzoi/issues/1648), [1780](https://github.com/WoofWare/borzoi/issues/1780)

**Suites.** borzoi-print
