//! Infer types for expressions and bindings whose meaning can be established
//! from the file and its dependencies. See [`infer_file`] for the inputs.
//!
//! # Why the position of a literal matters
//!
//! In `let n = 42`, F# infers `int` from the literal. A later use of `n`
//! can't change that choice. In `let n: int64 = 42`, the annotation gives
//! the same literal an expected type of `int64`. Even a string literal
//! can have a different type in context, as in `printfn "%d"`.
//!
//! We can use the natural type of a literal on the right of a simple,
//! unannotated binding. In argument lists, annotated bindings, measures
//! and collections, we need more information. Some literals such as `1I`
//! also need more information in isolation. The tests in
//! `tests/all/infer_literals_diff.rs` check both when we answer and when
//! we withhold the type.
//!
//! # When to resolve a constraint
//!
//! [`Gen::eq`] unifies types as soon as a binding imposes an equality.
//! For decisions where order matters, [`Gen::decide`] follows the F#
//! compiler's checking order. For example, member lookup needs the type
//! of the receiver at the dot. See [`Gen::decide_data_access`] and
//! [`Gen::infer_method_call`]. A later expression can reveal more about
//! the receiver, but using that information here could change the answer.
//!
//! We publish an expression's type only once all its variables have been
//! resolved. See [`TyTable::is_ground`].
//!
//! **Value-reference propagation.** Generation consults name resolution
//! ([`crate::resolve_file`]) to connect a value *use* to its binder:
//! each in-file binder gets an inference variable keyed by its `DefId`, and a
//! sound value binding `let y = <rhs>` unifies that variable with its RHS. The
//! RHS may itself be a value use (`let y = x`), so a binder's type propagates
//! down a `let z = y` chain.
//!
//! A use's type is emitted **only in that bare-`let`-RHS position** — the same
//! coercion-free position [`literal_ty`] relies on. Elsewhere (an argument, an
//! annotated binding, an `if`/`match` arm) F# may insert a *subsumption
//! coercion* — `s : string` flowing into an `obj` slot has expression type
//! `obj`, not `string` — so the use's type is **not** its binder's, and emitting
//! the binder's type there would violate D5.
//!
//! **Parentheses and tuples.** The coercion-free RHS typer
//! recurses through transparent parentheses (`let y = (x)`) and types a
//! reference tuple `(a, b, …)` as [`TyKind::Tuple`], recursing into each element
//! (still coercion-free — an unannotated tuple imposes no expected type on its
//! elements). A tuple-bound value hovers as `int * string`. Struct tuples and an
//! element we cannot type are deferred (the latter leaves the tuple un-ground
//! while its typeable siblings still emit).
//!
//! **The bidirectional spine and control flow.** RHS typing
//! is a recursive [`Gen::infer_expr`] threading an `expected` type
//! (bidirectional checking): `None` is *synth* mode — a coercion-free position
//! where the synthesized type *is* the elaborated one, so the node is emitted —
//! and `Some(_)` is *check* mode — a coercion-possible position where the node is
//! **not** emitted, since the elaborated type may be a coercion inference
//! doesn't model (no subtype relation). Check mode only suppresses emission
//! and propagates the mode to children; it deliberately adds no cross-constraint,
//! which without a subtype relation could only force equality and back-flow a
//! coerced type onto a binder. This is the permanent HM shape: function
//! application checks arguments against parameter types the same
//! way, and subtype-aware checking would *complete* the check-mode rule (relate
//! by subtyping, emit the coerced type) without replacing it. For
//! `if`/`then`/`else`, in synth mode the result is the then-branch's
//! synthesized type (and the whole `if` defers if that branch can't synthesize —
//! its type must not be taken from the coercible else), the else-branch is checked
//! against it; an `if` with no *final* `else` (a plain `if c then a` or an `elif`
//! chain that never terminates in `else`) results in `unit`, not the then-branch
//! type, so it too defers. In check mode both branches are checked. The result
//! flows to the binder and hover (`let r = if … then 1 else 2` ⇒ `int`).
//!
//! **Function bodies and `while` loops.** Generation walks the **body** of a
//! function binding (`let f x … = body`) and a `while` loop, so their
//! sub-expressions get typed — e.g. a function body that is an `if` emits its
//! result type (`let f c = if c then 1 else 2` ⇒ the `if` and the `1` type as
//! `int`). A function-binding body is coercion-free (synth); a `while` body is
//! checked against `unit`.
//!
//! **Lambdas.** A lambda `fun p1 … pn -> body` is checked as FCS checks it
//! ([`Gen::infer_lambda`]): for each parameter the expected type is split into
//! a domain and a result ([`Gen::function_split`]: a function type is taken
//! apart, a variable is equated with a fresh one, anything else is an error
//! that abandons the lambda), the parameter is checked against the domain, and
//! the body against the last result, synthesized where the lambda is. So a
//! lambda argument sees its domain before its body is checked: in
//! `xs |> List.map (fun s -> s.Length)` the pipe fixes `List.map`'s element
//! type before the lambda, and `s.Length` resolves. A parameter is a name, an
//! annotated name, `_` or `()`; a tuple parameter, which FCS elaborates
//! through a `let` that reshapes the enclosing declaration's typed tree,
//! declines. The lambdas that are a module-level binding's right-hand side,
//! or a function's body, are folded into its parameters by FCS, which keeps no
//! node for them ([`Gen::fold_binding_lambdas`]).
//!
//! **`TyKind::Fun`, monomorphic function types, and condition typing.**
//! A `let`-function binder carries a [`TyKind::Fun`] type built by currying its
//! parameter variables over the body's return variable
//! ([`Gen::function_type`]) — emitted (on [`InferredFile::def_type`]) only when
//! every operand is [`ground`](TyTable::is_ground), i.e. **monomorphic** functions
//! (`let f c = if c then 1 else 2` ⇒ `f : bool -> int`). A polymorphic function
//! (an un-grounded parameter or return) leaves an open variable and so is
//! published only if it generalises (below).
//!
//! **Condition typing.** A parameter is grounded by a real constraint, and one
//! that inference supplies is the `if`/`while` **condition** ([`Gen::constrain_bool`]): a condition admits *no*
//! subsumption — F# requires it to be exactly `bool` — so unifying it with
//! `bool` is a genuine equality, not the coercion-possible check of an `if`
//! branch. `let f c = if c then …` thus makes `c : bool` *inside* the function
//! type.
//!
//! A parameter has one variable, its binder's ([`Gen::param_var`]): its uses
//! read it, a condition decides it, and the function's `TyKind::Fun` is built
//! from it — alone, or as an element of a tupled parameter
//! ([`Gen::pattern_ty`]). A condition is a decision ([`Gen::decide`]), taken
//! only while the binding's prefix is faithful, so on ill-typed mid-edit code
//! (`let f c = (c, (c : int), if c then 1 else 2)`, where FCS keeps `int` and
//! reports the condition) the unmodelled ascription has ended the prefix before
//! the condition, which then binds nothing. A ground type read off the
//! parameter's variable is FCS's whether or not the binding is complete
//! (*The faithful prefix and taint*, below), so a function's type is published
//! when ground, and each parameter's with it ([`Gen::finish`]). A parameter
//! pattern outside the modelled shapes (a constructor, a literal, an annotation
//! outside the modelled set) gets a fresh variable no use reaches, so it never
//! grounds and the function defers.
//!
//! **`let`-generalisation, instantiation, and typar rendering.**
//! A function binding whose type is still *open* after solving may be
//! **generalised** — `let f x = x` ⇒ `f : 'a -> 'a` — with each use instantiating
//! the scheme afresh. This is the genuinely hard HM part, and its soundness is
//! **asymmetric** with everything above. By the invariants of *The faithful
//! prefix and taint* (below), every term the table gains is one FCS's derivation
//! gives the same variable, so a **ground** type read off the final table is
//! FCS's. But *openness* is not: a variable open for us may be ground for FCS
//! through a relation we do not model (`let f x = x + 1` has `x` open only
//! because `+` is unmodelled — FCS grounds it to `int`). Emitting `'a -> 'b` there
//! would be a wrong published type (a D5 violation). So a variable may be
//! quantified only when we can prove **every constraint FCS has on it is one we
//! modelled** — which needs this machinery:
//!
//! - **Per-binding walk-completeness** ([`Scope::complete`]). During one binding's
//!   generation, any sub-expression or pattern we do not fully model marks the
//!   binding *incomplete* (every `None`-return arm of [`Gen::infer_construct`], a
//!   deferred literal, an unresolved name, a struct/degenerate tuple, an
//!   `if` with no final `else`, an unmodelled parameter pattern, and a condition shape
//!   [`Gen::constrain_bool`] does not fully model — a compound `x && y` drops FCS
//!   constraints on `x`/`y`). Incomplete ⇒ **no generalisation** (ground emission
//!   is unaffected: a ground type is FCS's whether or not the binding is
//!   complete).
//! - **Poisoned variables** ([`Scope::poison`]). Check mode deliberately drops the
//!   relation between a checked expression and its expected type (there is no
//!   subtype relation); that dropped relation could ground *either* endpoint in FCS
//!   (`let f x = if true then x else 1` unifies `x` with `int` through the
//!   else-relation we drop). So [`Gen::infer_expr`] poisons the expected and
//!   returned variables of every check-mode call; at generalisation the set is
//!   closed one step (resolve each, poison every variable in the resolved term). A
//!   poisoned variable is never generalised (but *poisoned-and-ground* is fine,
//!   for the same reason).
//!
//! A parameter's variable can be ground (or a `Param`), but [`Gen::finish`]
//! publishes a parameter only where its function's type is published, and
//! nothing for a generic one. Parameter uses in
//! synth positions may emit (`let f x = if x then (1, x) else (2, x)` types the
//! tuple's `x` as `bool`), sound on a complete binding.
//!
//! Generalisation is **sequential per binding** (Algorithm W): [`Gen::let_binding`]
//! drains and solves each binding's constraints before the next, so a later use
//! sees the earlier binding's [scheme](BinderEnv::scheme). A **vid mark**
//! ([`InferTable::mark`]) taken at binding start makes the environment-freeness
//! check trivial (an open var inherited from an earlier binder has a smaller index,
//! so it defers this function rather than being quantified). At a function
//! binding's finalisation: resolve its type; if ground, emit it; else
//! generalise iff complete **and** every open var is created-this-binding and
//! unpoisoned — replacing those vars by [`TyKind::Param`]s numbered by first
//! appearance (DFS, argument-before-return) — else defer. A use of a scheme'd
//! binder ([`Gen::infer_construct`]'s [`Expr::Ident`] arm) instantiates with a
//! fresh var per distinct `Param`.
//!
//! **Function application.** `f x` is a
//! modelled construct ([`Gen::infer_app`]): the **function position** is
//! synthesized ([`Gen::infer_callee`]) but records **no** node — FCS emits a typed
//! node only at the whole application, never at the bare function-position use
//! (probed against the `types` oracle) — then fresh domain `d` and result `r`
//! variables are created and `Eq(tf, Fun(d, r))` is unified. That equality is
//! **genuinely true**: applying an in-file value forces a function shape (an
//! in-file binder cannot be a method group). The `App` node emits `r` in synth
//! positions (D5-safe: `r` is fixed by the `Eq` against the function's *own* type,
//! independent of how the argument coerces). A curried `f x y` is one spine,
//! split over every argument before any is checked, and so is an **infix**
//! application (see *Infix operators* below); a
//! **bracket indexer** (`arr[i]`, which the parser stores under `APP_EXPR` but F#
//! lowers to a member lookup, not an application), `TypeApp`, and applied
//! `DotGet` stay unmodelled ⇒ incomplete.
//!
//! **Member accesses decided at the access (fields and properties).** A
//! member access `recv.Name` where `Name` is a **field or non-indexer instance
//! property** on a **non-generic [`TyKind::Named`]** receiver resolved through the
//! [`AssemblyEnv`] types: `let s = "hi"` then `let n = s.Length` ⇒ `n : int`,
//! `let n = "hi".Length` ⇒ `int`, and chains / multi-dot access.
//!
//! - **Two parse shapes** (probed against `fcs-dump types` and the CST first):
//!   `s.Length` (a value receiver) is a **`LONG_IDENT_EXPR`** whose head token
//!   resolves to an in-file value binder and whose trailing segments are the
//!   members ([`Gen::infer_long_ident_member`]); `"hi".Length` / `(expr).Length`
//!   are a **`DotGet`** = a receiver *expression* + a member path
//!   ([`Gen::infer_dot_get`]). FCS emits a node at the *whole* access (the member
//!   result) **and** at the receiver (its own value), never at the bare `.Name` —
//!   so generation emits the receiver at its own range (synth: a member access
//!   never coerces its receiver) and the whole access at the node range.
//! - **Decided at the dot.** FCS looks a member up on what it knows of the
//!   receiver's type at the dot, and so does the walk
//!   ([`Gen::decide_data_access`], segment by segment for a chain): a member of
//!   a non-generic named type binds the access's result to the member's type
//!   ([`Gen::wake_member`]); a field of a record the project declares, to the
//!   field's ([`Gen::wake_record_field`]). Anything else — a variable receiver
//!   (FS0072, or a lookup on `obj` after FCS solves what it can), a generic one,
//!   an array, tuple, function or type parameter, a name no member answers — is
//!   **declined**: it records nothing, its result is tainted, and the prefix
//!   ends, each with its census reason ([`Incomplete::IndeterminateReceiver`]
//!   and its siblings). Arrays' `.Length` is intrinsic, out of scope.
//! - **Lookup + bridge.** [`AssemblyEnv::lookup_type`] (the receiver type, arity 0)
//!   then `AssemblyEnv::instance_data_member_ty` (a *single unambiguous* public
//!   instance field / non-indexer property, resolved across the receiver's base
//!   chain — a property + method group of the same name, an indexer, a method, an
//!   event, or a static all defer), bridged to a [`Ty`] by [`crate::member_ty`] (primitives,
//!   non-generic non-nested named types, plain vectors; everything else, incl.
//!   generic member types, defers). Any miss is silence (D5), never an error.
//! - **Poison.** The receiver and result variables of an access are poisoned
//!   ([`Gen::decide_data_access`]) — an undecided access must never let either
//!   generalise (`let f x = (x.Foo, x)` defers, not a bogus `'a -> 'b * 'a`),
//!   while a ground emission is unaffected. A field of a project record is the
//!   exception: its access relates the receiver to a fresh instance of the
//!   record and the result to the field's type, all FCS relates there, so
//!   `let g (p: R<'a>) = p.B` generalises to `R<'a> -> 'a`.
//!
//! **The member-resolution side-table.** An access decided to a member records
//! the member's identity at the member-name use range in
//! [`InferredFile::member_resolutions`], in the resolver's own
//! [`Resolution::Member`] `{ parent, idx }` shape, so every LSP rendering /
//! navigation path is uniform ([`Gen::record_member`]) — recorded only for a
//! member identified at the access, never a guess (D5). The LSP layers this
//! over the resolver's `Deferred(QualifiedAccess)` at a member-name range for
//! hover / go-to-definition; dot-completion is served from the receiver's type
//! at the access, recorded before each dot where it is ground there
//! ([`InferredFile::receiver_type_at`], `receivers.rs`).
//!
//! **Argument checks at the argument's entry.** FCS relates an expression to
//! its expected type (`UnifyOverallType`) by an equality first, undone if it
//! fails, then a conversion that binds nothing inference models; subsumption
//! enters only through the flexible variables of a loosened use (below) and
//! of an applied union case's fields ([`Gen::case_use`]). It takes the
//! relation at a point fixed by the expression's form: an application relates
//! its result before its arguments are checked (`Propagate`), a tuple splits a
//! tuple or variable expected type before its elements, a branch is checked
//! against the overall type itself, a body against its return annotation, a
//! leaf as it is checked, a member access once it is resolved. The walk hands
//! the expected type down ([`Expected`]) and each form relates it there
//! ([`Gen::relate`]): `g (singleton y)` with `g : obj list -> int` relates
//! `'T list` to `obj list` before `y` is checked, so `y : string` coerces to
//! `obj` where checking `singleton y` first would fail. An expected type FCS
//! knows and inference does not — a method argument's, which FCS may relate to
//! the parameter of the one overload the arity leaves
//! (`UnifyUniqueOverloading`) before anything inside the argument — is
//! [`Expected::Unknown`]: each relation FCS would take against it taints what
//! it touches, where FCS would take it.
//!
//! **Code that F# may skip.** F# checks a lambda, a union case with its
//! fields, a tuple, an `if` without an `else`, and a `while` against the type
//! that is expected of them before it looks inside. If that check fails, it
//! skips the inside. It also drops a lambda, a function or a `let` if it rejects
//! its pattern. We often can't tell whether either happens ([`Gen::inside`]).
//! Then we publish nothing from inside that code, and nothing outside it that
//! depends on it. To be sure of the second, we infer the file twice
//! ([`Assumption`]).
//!
//! **The faithful prefix and taint.** A decision ([`Gen::decide`]) is taken
//! only while the binding's prefix is faithful ([`Scope::complete`]): the
//! table then holds what FCS's does, but for its *tainted* classes — those a
//! relation FCS took and inference did not may have bound
//! ([`Gen::taint`]). The prefix ends, and is never regained in the binding,
//! at an unmodelled construct (every [`Scope::mark_incomplete`]), a declined
//! access, a unification that fails with an open variable on one side
//! ([`Incomplete::OpenUnifyFailure`]: FCS's error path is not atomic), a
//! decision that would fix a loosened variable bounded by a type other than
//! `obj` ([`Incomplete::BoundedFlex`]), and a constraint a unification leaves
//! violated or undecided. A failure between two ground types does not end it:
//! FCS binds nothing there either. A decision touching a tainted class, or a
//! variable an earlier binding owns, declines: its sides are tainted and
//! poisoned. Three invariants make reading the final table sound:
//!
//! - every site that can bind a variable it did not just create to a term is
//!   a decision that reads the flag and the taint — enforced in [`Gen::eq`],
//!   which while the prefix is faithful refuses to bind a tainted class
//!   ([`InferredFile::refused_equalities`] counts what it refuses, and the
//!   corpus expects none);
//! - taint is placed where FCS takes the relation inference does not;
//! - no decision is taken once the prefix has ended, and once it has, an
//!   equality gives a term only to a class made purely of the variables its
//!   site has just made ([`Gen::eq`], [`Own`]), so every term the table gains
//!   then is one FCS gives those variables too.
//!
//! Reading the final table is sound by these alone: every term the table gains
//! is one FCS's derivation gives the same variable, so a ground type read off
//! it is FCS's whether or not the binding is complete.
//!
//! **A member lookup is not a decision.** An access whose receiver is ground
//! at its dot, and a call whose arguments are ground when it resolves, are
//! decided after the prefix has ended too: the lookup is a function of types
//! FCS has, and binds only the access's own result ([`Own`]). What a method
//! call relates before its arguments — its one candidate's return to the
//! call's expected type, each argument to its parameter — is a decision, so
//! declines once the prefix has ended. A method call's arguments are checked
//! under the regime FCS chooses from the call's shape before any argument is
//! checked ([`CallRegime`](members::CallRegime)):
//!
//! | candidates of the call's shape | the arguments | the resolution |
//! |---|---|---|
//! | one | against its parameters, related first with its return | that candidate |
//! | several | against fresh types | on ground argument types, else declined |
//! | none, or not read | after the prefix ends, against an unknown type | declined |
//!
//! FCS checks a call's arguments in source order: a lambda among them is
//! checked where it stands, with only the overloads the arguments before it
//! leave to give its parameters types, not after the others.
//!
//! Generalisation still needs the whole binding complete, and a binding that
//! declares type variables is still held to them at its close
//! ([`Gen::withhold_if_not_rigid`]): a later construct can make FCS reject the
//! whole declaration.
//!
//! **Loosening at each use.** FCS gives a use of a value a type the
//! definition does not have (`MakeApplicableExprWithFlex`): every parameter of
//! a type that is not sealed becomes a fresh variable that is a subtype of it,
//! so `let g y = fo y` with `fo : obj -> int` keeps `g : 'a -> int`, and
//! `let g = fo` is `'a -> int` too. [`Gen::value_use`] models that wherever
//! the value's type is known at the use, so an argument check against a
//! function type relates the argument's type FCS has.
//!
//! **Method-call typing.** A method call
//! `recv.Method(args)` types as the chosen member's **return** type:
//! `let h = s.GetHashCode()` ⇒ `int`, `let t = s.GetType()` ⇒ `System.Type`.
//!
//! - **Parse shape.** A method call is an **`App` whose callee is a member access**
//!   (`APP_EXPR[ LONG_IDENT_EXPR[s.M] / DOT_GET_EXPR["hi".M], arg ]`), and FCS emits
//!   its `call:instance` node at the *whole* application, typed as the return type,
//!   with the receiver its own node. [`Gen::infer_app`] routes a member-access
//!   callee to [`Gen::infer_method_call`].
//! - **FCS's order.** The receiver and any data member before the method are
//!   decided at their dots; the method group is looked up on the receiver's
//!   type at the dot; the regime the arguments are checked under
//!   ([`CallRegime`](members::CallRegime)) is chosen from how many candidates of the group have the
//!   call's shape ([`call_forms`]: a `[<ParamArray>]` method is two at
//!   exactly its declared count), before any argument is checked; then the
//!   arguments, in source order; then the resolution. With **one** candidate
//!   FCS relates its parameters to the arguments' types and its return to the
//!   call's expected type first (`UnifyUniqueOverloading`), so each argument
//!   is checked against its parameter and `s.Substring(p)` fixes `p : int`
//!   ([`Gen::unique_call`]). With **several**, each argument is checked
//!   against a fresh type and the call is resolved on the arguments' types,
//!   by the OV-6 engine, only when each is ground ([`Gen::several_call`]).
//!   Anything else — a receiver not known at the dot, no member identified, a
//!   group an extension may join, no candidate of the call's shape, a named
//!   argument, a lambda or other shaped argument — declines before the
//!   arguments are walked ([`Gen::undecided_call`]): FCS reports a member it
//!   does not find before it checks any argument.
//! - **Well-formedness.** A call no candidate has the shape of is not typed as
//!   any member's: FCS reports it and types it `obj` or by the error. So each
//!   of these declines fully (no type, no recorded resolution): a wrong
//!   **arity** (`s.ToLowerInvariant(1)`, `s.Insert()`), a **parenthesized
//!   unit** (`s.ToLowerInvariant(())` is one unit argument, not zero), a
//!   **named argument** (`s.Insert(foo = 0, …)` — [`is_named_arg`](members::is_named_arg), names
//!   unvalidated here), and an extra-parenthesized tuple (`s.Insert((0,
//!   "z"))`, which FCS elaborates as a method-value `application`, so only the
//!   one call-parenthesis layer is peeled and it counts as a single argument).
//! - **Void returns are `unit`.** A `void`-returning method's call type is F#'s
//!   `unit` ([`Gen::readable_member_type`]) — bridging it would give the wrong
//!   `System.Void`.
//! - **A method call emits no node inside itself** (`gen_member_access`'s receiver,
//!   the argument's sub-expressions). FCS lowers a rejected / ill-formed call to a
//!   single node and emits nothing inside it, and a receiver's `result` can even be
//!   grounded by a *surrounding* constraint (`f (s.ToLowerInvariant(1))` grounds the
//!   bad call to `f`'s domain), so gating a receiver on its *own* groundness is
//!   unsound. [`Gen::infer_method_call`] therefore **discards** every emission its
//!   receiver / argument walk produces — the receiver's *type* still flows to the
//!   lookup (its hover comes from name resolution); only its expression-*node* is
//!   dropped. The whole-call node (emitted by the caller) is read back only when
//!   ground, and a declined call's `result` stays open, so it drops naturally.
//! - **Chaining is free.** A method result feeding a further access
//!   (`s.ToLowerInvariant().Length`) is decided before the access after it.
//! - **LSP.** A call's member is recorded in `member_resolutions` exactly as a
//!   data member's is ([`Gen::record_member`]), so the hover / go-to-def path
//!   serves a called method name too.
//!
//! **Expression-level `let … in` and sequences.** A function body with a
//! local `let` or a statement is walked
//! ([`Gen::infer_let_in`], [`Gen::infer_sequential`]); the bang, `use` and
//! `rec` forms stay unmodelled.
//!
//! - **A local is typed only when its RHS is ground on its own.** F# generalises
//!   an eligible local, so a variable shared by every use is wrong for it (see
//!   [`Gen::local_binding`]). After the RHS is walked, the constraints so far are
//!   walked — the relations FCS has applied by then are in the table — and a
//!   binder still open marks the binding incomplete, which ends its prefix, so
//!   no later decision can ground the local.
//! - **A statement is a check position whose unit relation is dropped.** FCS
//!   unifies a statement's type with `unit`; a statement type that is not ground
//!   after settling therefore marks the binding incomplete too.
//! - **Emission follows FCS's nodes.** A sequence records one node at its full
//!   range, typed as its last statement; a statement's root records nothing (FCS
//!   puts a synthetic `unit` node there when its type is not `unit`); a `let … in`
//!   records nothing (FCS keys that node at the binder's identifier, typed as the
//!   body). A local binder publishes its type through `def_type`, checked by the
//!   `binder-types` oracle, which walks declaration bodies for local `let`s.
//!   That publication is an emission like a node's, and FCS keeps neither
//!   inside the operand of a construct it **rejects**. Three rules follow, each
//!   applying to nodes and locals alike: a method call keeps nothing inside
//!   itself and a check-mode subtree records nothing
//!   ([`Emissions::discard_since`], [`Gen::infer_expr_inner`]) — a local's
//!   RHS is a synth position that can sit inside a check position, which is
//!   where FCS rejects an application; and a member access's receiver is
//!   kept only where the access resolves ([`Gen::gen_member_access`]), since FCS drops the
//!   receiver of `(1).Length` or `s.Length.Foo` too.
//! - **A condition is a decision on the parameter.** While the prefix is
//!   faithful a condition on a parameter is FCS's equality at that point, on
//!   the parameter's one variable: it binds that variable, which the uses
//!   read and the function's type is built from, to `bool`
//!   ([`Gen::constrain_bool`]);
//!   an earlier use that fixed the parameter makes it a failure between ground
//!   types, which binds nothing. Once the prefix has ended, or on a tainted
//!   binder, a condition binds nothing. A parameter whose annotation names an
//!   implicitly scoped type variable (below) is reached through every other
//!   mention of the variable too, so a condition on it never grounds.
//! - **A type variable in a function's head is one variable per name.** FCS
//!   creates `'a` at its first mention in a module-level declaration and
//!   reads every later mention as the same, ordinary inference variable, which
//!   the body may fix (FS0064) and what is left generalises. So the head's
//!   annotations — parameters and return — read each name as one fresh
//!   variable ([`Gen::open_head_typars`]); a parameter so annotated is an
//!   unannotated one whose variable is tied to that structure, and a
//!   return annotation's check discharges as the equality FCS tries first.
//!   A mention anywhere else (a lambda's annotation, a local's, a type
//!   application) is the same variable, so a body mentioning one of the
//!   head's names declines the head's, as does a head with `<'a>`, `^a` or
//!   `'_a`.
//!
//! **Infix operators.** `a OP b` parses as `App(App(OP, a), b)` with the inner
//! application marked infix, and FCS checks it exactly as the application
//! `OP a b`: the operator's value, then the left operand, then the right. So it
//! is typed as one spine ([`Gen::infer_app`]) with the operator at its head —
//! no node inside, as for any curried call.
//! The operator's value is whatever the resolver says its token names
//! ([`Gen::operator_value`]): an in-file definition is an applied value like
//! any other, and an assembly's operator is a use of an assembly value (below).
//! Only a signature with no constraint on any type parameter
//! qualifies — `+` and `=` decline — since an unconstrained type parameter is
//! all an instantiation models. Everything else declines with an
//! [`Incomplete::Operator`] reason.
//!
//! **Assembly values.** A use the resolver resolved to a referenced F#
//! assembly's module function or value — a bare name at its token, a
//! qualified `List.map` over the whole path — is typed as FCS types a use of a
//! value (`TcVal`): the member's IL signature read as its F# type
//! ([`crate::function_ty::module_function_scheme`]), instantiated and loosened
//! as a generalised in-file binder's is ([`Gen::nonlocal_value_use`]). A
//! module-qualified callee is a value application, not a method call. What
//! the reading declines records [`Incomplete::AssemblyValue`].
//!
//! **Preceding files' values.** A use the resolver resolved to an earlier
//! Compile-order file's top-level value ([`Resolution::Item`] of an item this
//! file does not own) is typed from what that file's inference published for
//! the binder ([`PrecedingTypes`], threaded by [`crate::infer_project()`]): its
//! ground type or generalised scheme, instantiated and loosened exactly as an
//! in-file scheme's use is ([`Gen::nonlocal_value_use`], and
//! [`Gen::receiver_var`] for a member access's receiver). FCS fixed that type
//! when it checked the earlier file, so nothing in this file can change it.
//! A value the earlier file published no type for records
//! [`Incomplete::PrecedingValue`] with that file's reason; the verdict each
//! module-level binder publishes is decided in [`Gen::finish`].
//!
//! [D8]: ../../../docs/type-checker-plan.md

use std::cell::RefCell;

use borzoi_assembly::{
    EntityKind, EqualityComparison, FSharpConstraints, Member, MemberMeasures, MethodLike,
    ParamDefault, Primitive, TypeRef,
};
use borzoi_cst::syntax::{
    AppExpr, AstNode, AttributeList, Binding, ConstExpr, DotGetExpr, Expr, FunExpr, IfThenElseExpr,
    ImplFile, LetDecl, LetOrUseExpr, LongIdent, LongIdentExpr, LongIdentPat, MatchExpr, MemberDefn,
    MemberLeading, MemberMethod, ModuleOrNamespace, ModuleOrNamespaceKind, NamedPat,
    NestedModuleDecl, ParenPat, Pat, RecordRepr, RecordReprItem, SequentialExpr, SyntaxKind,
    SyntaxNode, SyntaxToken, TupleSegment, Type, TypeDefn, TypeDefnRepr, TypedPat, UnionRepr,
    VarType,
};
use borzoi_cst::syntax::{TextRange, TextSize};

use crate::assembly_env::{AssemblyEnv, EntityHandle, MemberIndex};
use crate::def::{DefId, DefKind};
use crate::function_ty::{
    Arith, Builtin, FunctionTyGap, ModuleFunctionScheme, UnionCaseScheme, builtin_operator,
    module_function_scheme, union_case_scheme,
};
use crate::hash::{HashMap, HashSet};
use crate::infer_project::{ModuleValue, PrecedingGap, PrecedingTypes};
use crate::match_reach::{ClausePat, ConstKind, Ctor, provably_reachable};
use crate::member_ty::type_ref_to_ty;
use crate::names::NameTable;
use crate::node_span::NodeSpans;
use crate::overload::{CallForm, call_forms};
use crate::qnof::QualifiedNameOfFile;
use crate::resolve::{CaseKind, ItemId, Resolution, ResolvedFile};
use crate::ty::{MAX_TYPE_DEPTH, Ty, TyKind, TyPath, TyTable, TyVid, TypeBudgetExceeded};
#[cfg(test)]
use crate::unify::Head;
use crate::unify::{InferTable, TypeWalks, VarMark};

mod annotations;
mod application;
mod binder_env;
mod bindings;
mod builtins;
mod decide;
mod emissions;
mod expr;
mod extension_scope;
pub(crate) use extension_scope::ExtensionScope;
pub use extension_scope::GateInput;
mod facts;
mod finish;
mod generalise;
mod inside;
mod lambdas;
mod literals;
mod member_bodies;
mod members;
mod patterns;
mod project_types;
mod receivers;
mod scope;
mod solve;
mod solver;
mod subsumption;
mod syntax;
#[cfg(test)]
mod tests;
mod typar_constraints;
mod values;

// Every submodule reads its siblings' items, and this module's, through
// `use super::*`: the names below are what each makes visible to the rest.
use annotations::*;
use binder_env::BinderEnv;
use decide::*;
use emissions::{EmissionMark, Emissions, Node, Receiver};
use facts::*;
use finish::*;
use inside::*;
use literals::*;
use patterns::*;
use project_types::*;
use receivers::*;
use scope::*;
use solver::*;
use subsumption::*;
use syntax::*;
use typar_constraints::*;
use values::Use;

pub(crate) use annotations::{
    case_rejected_by_attributes, constrained_parameter, error_compiler_message,
    rejected_by_attributes,
};
pub(crate) use builtins::is_conversion_target;
#[cfg(feature = "test-support")]
pub(crate) use project_types::rekey_records;
pub(crate) use project_types::{ProjectCase, ProjectField, ProjectRecord, ProjectRecords};

/// Types and member lookups for one implementation file. Missing entries mean
/// inference couldn't establish an answer.
///
/// - For the type of an expression such as `42`, call [`Self::type_at`] with its range.
/// - For the type of a named value, call [`Self::def_type`] with its definition ID. A use of the value can have a different type after a coercion.
/// - For completion after a dot, call [`Self::receiver_type_at`] with the dot's range.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct InferredFile {
    types: HashMap<TextRange, Ty>,
    def_types: HashMap<DefId, Ty>,
    /// Each resolved **member access** keyed by the member-name use range → the
    /// member's identity, in the resolver's own [`Resolution::Member`] shape
    /// (Stage 3.3b). Populated only on a successful, single-candidate `HasMember`
    /// wake ([`Gen::wake_member`]) — never from a guess — so the LSP can layer it
    /// over the resolver's `Deferred(QualifiedAccess)` at a member-name range and
    /// serve hover / go-to-definition identically to a resolver-resolved member
    /// (`System.Console.WriteLine`). Absent means "no sound answer" (D5).
    member_resolutions: HashMap<TextRange, Resolution>,
    /// Each counted binding's incompleteness reasons, in walk order; empty for
    /// a complete binding. See [`Self::incompleteness`].
    incompleteness: Vec<Vec<Incomplete>>,
    /// Each member access's **receiver** type at the access, keyed by the
    /// range of the dot after the receiver — recorded whether or not the
    /// access resolves, but not in code that F# may skip ([`Gen::inside`]). See
    /// [`Self::receiver_type_at`].
    receiver_types: HashMap<TextRange, Ty>,
    /// The parameters whose published type is their annotation. See
    /// [`Self::parameter_annotation`].
    annotated_params: HashSet<DefId>,
    /// What this file publishes for each binder a module-level `let` binds:
    /// its certain type, or why it has none — read for the binders the file
    /// exports by [`FileContribution::of`], like every field below.
    ///
    /// [`FileContribution::of`]: crate::infer_project::FileContribution::of
    module_values: HashMap<DefId, ModuleValue>,
    /// The types this file declares that an annotation may name as a
    /// [`TyKind::Project`], with their path and arity, so a later file's
    /// annotation naming one ([`Resolution::EarlierFileType`]) bridges exactly
    /// as this file's would.
    project_types: HashMap<DefId, (TyPath, usize)>,
    /// The cases of this file's unions inference types, by the case's item,
    /// so a later file's use of one types exactly as this file's would.
    project_cases: HashMap<ItemId, ProjectCase>,
    /// How many constructor-like declarations of each name the file makes,
    /// for later files' case screen: its declarations alone, since no later
    /// file can name a local
    /// ([`project_types::ConstructorNameReach::LaterFiles`]).
    constructor_names: HashMap<String, usize>,
    /// The records this file declares whose fields inference reads.
    project_records: ProjectRecords,
    /// See [`Self::deepest_expression_walk`].
    deepest_expr_depth: usize,
    /// See [`Self::type_budget_exceeded`].
    type_budget_exceeded: Option<TypeBudgetExceeded>,
    /// See [`Self::type_walks`].
    type_walks: TypeWalks,
    /// See [`Self::refused_equalities`].
    refused_equalities: usize,
}

impl InferredFile {
    /// This file's inference with every type's paths translated from `from`'s
    /// table to `to`'s, so it compares with an inference made against `to`.
    #[cfg(feature = "test-support")]
    pub(crate) fn rekey_names(&self, from: &AssemblyEnv, to: &AssemblyEnv) -> InferredFile {
        let InferredFile {
            types,
            def_types,
            member_resolutions,
            incompleteness,
            receiver_types,
            annotated_params,
            module_values,
            project_types,
            project_cases,
            constructor_names,
            project_records,
            deepest_expr_depth,
            type_budget_exceeded,
            type_walks,
            refused_equalities,
        } = self;
        let tys = |map: &HashMap<TextRange, Ty>| {
            map.iter()
                .map(|(range, ty)| (*range, ty.rekey(from, to)))
                .collect()
        };
        InferredFile {
            types: tys(types),
            def_types: def_types
                .iter()
                .map(|(def, ty)| (*def, ty.rekey(from, to)))
                .collect(),
            member_resolutions: member_resolutions.clone(),
            incompleteness: incompleteness.clone(),
            receiver_types: tys(receiver_types),
            annotated_params: annotated_params.clone(),
            module_values: module_values
                .iter()
                .map(|(def, value)| (*def, value.rekey(from, to)))
                .collect(),
            project_types: project_types
                .iter()
                .map(|(def, (path, arity))| (*def, (path.rekey(from.names(), to.names()), *arity)))
                .collect(),
            project_cases: project_cases
                .iter()
                .map(|(id, case)| (*id, case.rekey(from, to)))
                .collect(),
            constructor_names: constructor_names.clone(),
            project_records: rekey_records(project_records, from, to),
            deepest_expr_depth: *deepest_expr_depth,
            type_budget_exceeded: *type_budget_exceeded,
            type_walks: *type_walks,
            refused_equalities: *refused_equalities,
        }
    }

    /// Maximum number of nested expressions visited at once. Use this to
    /// measure how deep the recursion went.
    pub fn deepest_expression_walk(&self) -> usize {
        self.deepest_expr_depth
    }

    /// Which size limit the file reached, if any. When a type exceeds
    /// [`crate::MAX_TYPE_NODES`] or [`MAX_TYPE_DEPTH`], inference withholds all
    /// inferred types in the file.
    pub fn type_budget_exceeded(&self) -> Option<TypeBudgetExceeded> {
        self.type_budget_exceeded
    }

    /// Largest types examined during inference. Compare these sizes with
    /// [`crate::MAX_TYPE_NODES`] and [`MAX_TYPE_DEPTH`].
    pub fn type_walks(&self) -> TypeWalks {
        self.type_walks
    }

    /// Number of equalities inference skipped because applying them could give
    /// a variable a different type from the one F# assigns.
    pub fn refused_equalities(&self) -> usize {
        self.refused_equalities
    }

    /// The inferred type of the expression at `range`, if one was assigned.
    pub fn type_at(&self, range: TextRange) -> Option<&Ty> {
        self.types.get(&range)
    }

    /// The expressions whose types we know, indexed by source range.
    pub fn types(&self) -> &HashMap<TextRange, Ty> {
        &self.types
    }

    /// The type of the value defined by `def`, if known. This describes the
    /// value itself, even if F# converts it at a particular use.
    pub fn def_type(&self, def: DefId) -> Option<&Ty> {
        self.def_types.get(&def)
    }

    /// Types of definitions in this file. Use [`crate::ResolvedFile::def`] with
    /// the same [`DefId`] to find the declaration.
    pub fn def_types(&self) -> &HashMap<DefId, Ty> {
        &self.def_types
    }

    /// Look up a member that inference could identify from the receiver's type.
    /// For `s.Length`, pass the range of `Length`. Returns
    /// [`Resolution::Member`] if successful and `None` if the member is
    /// missing, ambiguous or unknown.
    pub fn member_resolution_at(&self, range: TextRange) -> Option<Resolution> {
        self.member_resolutions.get(&range).copied()
    }

    /// Members identified during type inference, indexed by the range of the
    /// member name. These can fill gaps left by name resolution.
    pub fn member_resolutions(&self) -> &HashMap<TextRange, Resolution> {
        &self.member_resolutions
    }

    /// What was the receiver's type at this dot? For example, in
    /// `s.Length.CompareTo` the first dot asks about `s` and the second about
    /// `s.Length`.
    ///
    /// Use this for completion even when the member is incomplete. In `s.` you
    /// can still get the type of `s` if the missing member caused the file's
    /// first parse error requiring recovery.
    ///
    /// A later use can establish the type too late for this lookup. For
    /// example, in `(x.Le, g x)`, knowing what `g` accepts doesn't establish
    /// the type of `x` at the earlier dot.
    pub fn receiver_type_at(&self, dot: TextRange) -> Option<&Ty> {
        self.receiver_types.get(&dot)
    }

    /// Return a parameter's type if its annotation established the type before
    /// the body was checked. A parameter whose type was inferred from the body
    /// may have a [`Self::def_type`] but no annotation.
    pub fn parameter_annotation(&self, def: DefId) -> Option<&Ty> {
        if self.annotated_params.contains(&def) {
            self.def_types.get(&def)
        } else {
            None
        }
    }

    /// All receiver types known at the point of access, indexed by the range of
    /// each dot.
    pub fn receiver_types(&self) -> impl Iterator<Item = (TextRange, &Ty)> + '_ {
        self.receiver_types.iter().map(|(&dot, ty)| (dot, ty))
    }

    /// Why inference stopped short for each binding or member it examined, in traversal
    /// order. A complete binding has an empty list. A reason can appear several
    /// times.
    ///
    /// These counts include bindings skipped because of their annotations. They
    /// exclude other bindings skipped entirely, such as `let rec` groups. Use
    /// this to measure coverage, not to report errors to users.
    pub fn incompleteness(&self) -> &[Vec<Incomplete>] {
        &self.incompleteness
    }

    /// What this file publishes for the module-level binder `def`, or `None`
    /// when `def` is not one the walk met as a module-level binder.
    pub(crate) fn module_value(&self, def: DefId) -> Option<&ModuleValue> {
        self.module_values.get(&def)
    }

    /// Every type this file declares that an annotation bridges, with its
    /// path and arity. See [`Self::project_types`](InferredFile).
    pub(crate) fn project_types(&self) -> &HashMap<DefId, (TyPath, usize)> {
        &self.project_types
    }

    /// Every case of this file's unions that inference types, by the case's
    /// item. See [`Self::project_cases`](InferredFile).
    pub(crate) fn project_cases(&self) -> &HashMap<ItemId, ProjectCase> {
        &self.project_cases
    }

    /// How many constructor-like declarations of each name the file makes.
    /// See [`Self::constructor_names`](InferredFile).
    pub(crate) fn constructor_names(&self) -> &HashMap<String, usize> {
        &self.constructor_names
    }

    /// Every record this file declares whose fields inference reads. See
    /// [`Self::project_records`](InferredFile).
    pub(crate) fn project_records(&self) -> &ProjectRecords {
        &self.project_records
    }

    /// The type that a record of this file declares for its field `field`, over the
    /// record's type parameters: `'a` for `V` in `type Box<'a> = { V: 'a }`. `None`
    /// if inference doesn't read the field.
    pub fn declared_field_type(&self, field: DefId) -> Option<&Ty> {
        let mut fields = self
            .project_records
            .values()
            .flat_map(|record| record.fields.values());
        fields.find(|f| f.def == field).map(|f| &f.ty)
    }

    /// Number of expressions with a known type. This excludes the separate maps
    /// for definitions and receivers.
    pub fn len(&self) -> usize {
        self.types.len()
    }

    /// Whether [`Self::types`] is empty.
    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }
}

/// Why inference couldn't finish checking a binding. An incomplete binding can
/// still have known types for some expressions.
/// [`InferredFile::incompleteness`] lists the reasons for each binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Incomplete {
    /// The expression has a syntax kind that inference doesn't handle.
    Unmodelled(SyntaxKind),
    /// The name didn't resolve to a local value, a member of an assembly or a
    /// top-level value from an earlier file.
    NotInFileValue,
    /// An earlier file didn't supply the type of its top-level value.
    PrecedingValue(PrecedingGap),
    /// The body of a member has something that F# may check in another way, or
    /// not at all, if it has the wrong type. We don't read such a body.
    MemberBody,
    /// We couldn't recover the F# type of a referenced member such as
    /// `List.map`.
    AssemblyValue(FunctionTyGap),
    /// The access starts with a qualified path, for example `String.Join` or
    /// `M.v.Length`.
    QualifiedPath,
    /// A literal such as `1I` or `__LINE__` needs more context.
    DeferredLiteral,
    /// The lambda has an unsupported parameter pattern.
    LambdaParameter(SyntaxKind),
    /// F# expected a non-function type and stopped before checking the lambda
    /// body.
    LambdaNotAFunction,
    /// The parameter annotation or the `()` pattern didn't match the expected
    /// argument type.
    LambdaParameterMismatch,
    /// Inference doesn't handle the `unit` result of this `while` loop.
    While,
    /// An `if` without a final `else` must return `unit`.
    ElselessIf,
    /// A struct tuple.
    StructTuple,
    /// A local `let` goes beyond a simple pattern and right-hand side, for
    /// example by declaring a function.
    LocalBindingShape,
    /// The type of a local value still had unknown parts when the value was
    /// bound.
    OpenLocal,
    /// The statement's type still had unknown parts when checked.
    OpenStatement,
    /// Unsupported condition, such as `x && y` or a call.
    ConditionShape,
    /// The condition names something other than a parameter of this binding.
    ConditionNotParameter,
    /// Inference couldn't establish whether the parameter in the condition is a
    /// boolean.
    ConditionUndecided,
    /// Unsupported pattern annotation or an annotation on a pattern other than
    /// a name.
    PatternAnnotation,
    /// Inference doesn't look up members on this project-defined type.
    ProjectTypeMember,
    /// An unsupported annotation prevented inference for the entire
    /// module-level binding, for example a return type in `let f x : T = …`.
    BindingAnnotation,
    /// The body of a function such as `let f<'a> …` fixes or merges an
    /// explicitly declared type variable, which F# rejects.
    RigidTypeVariable,
    /// The binding uses a function or a value that F# may have dropped because it
    /// rejects a pattern in it, for example a parameter's.
    DroppedFunction,
    /// F# may accept a subtype at this use, but inference didn't allow for that
    /// conversion.
    LoosenedUse,
    /// The type of the receiver was still unknown at the point of the member
    /// access.
    IndeterminateReceiver,
    /// The receiver was generic. Looking up its type by name alone could select
    /// a different, non-generic type.
    GenericReceiver,
    /// The receiver was an array, tuple, function or type parameter. Inference
    /// couldn't use it for a member lookup in an assembly.
    ReceiverShape,
    /// No single member could be identified. The member may be absent or the
    /// information about the receiver or its members may be incomplete.
    NoSuchMember,
    /// An extension member with this name could join the candidate methods in
    /// scope.
    ExtensionInScope,
    /// Inference found the candidate methods but couldn't choose an overload.
    /// For example, two candidates might accept the arguments.
    OverloadUnresolved,
    /// Unification failed with an unknown type on one side. F# might still have
    /// solved some of the variables.
    OpenUnifyFailure,
    /// Solving the constraint would require checking a subtype relationship
    /// with a type other than `obj`.
    BoundedFlex,
    /// We couldn't determine the F# type of a union case from a referenced
    /// assembly.
    AssemblyCase(FunctionTyGap),
    /// A pattern doesn't match the type of the value being tested.
    PatternMismatch,
    /// The compiler can omit this unreachable match clause.
    UnreachableClause,
    /// A type annotation in a `let` pattern requires a conversion of the value
    /// being bound.
    CoercedPattern,
    /// A name bound twice in one binding's parameters or pattern.
    DuplicateBinder,
    /// The pattern would constrain a type variable left open by an earlier
    /// binding.
    InheritedOpen,
    /// An unsupported pattern, identified by its syntax kind.
    PatternShape(SyntaxKind),
    /// The expression being called has an unsupported syntax kind, for example
    /// an explicit type application.
    CalleeShape(SyntaxKind),
    /// A method call has an unsupported receiver or method expression.
    MethodCallee(SyntaxKind),
    /// Unsupported member path, for example one containing an active pattern.
    MemberAccessShape,
    /// The method arguments aren't a simple positional list.
    MethodArgShape,
    /// The parser had to recover, for example from a missing expression.
    Recovery,
    /// An attribute such as `[<Obsolete>]` could make F# reject this use of a
    /// value in the same file.
    RejectedUse,
    /// We couldn't determine the type of the infix operator.
    Operator(OperatorGap),
    /// An `equality` or `comparison` constraint failed or couldn't be checked.
    Constraint(ConstraintGap),
    /// We couldn't determine the result of a built-in operation such as `a +
    /// b`, `-a` or `int a`.
    Builtin(BuiltinGap),
}

/// Why inference couldn't type a built-in operator or conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BuiltinGap {
    /// An operand type is still unknown. F# may solve it later or supply a
    /// default.
    OpenOperand,
    /// The operand types are incompatible. F# rejects this operation with
    /// FS0001.
    Violated,
    /// Inference lacks the rules for these types. The result may depend on
    /// user-defined operators, an enum's underlying type or a unit of measure.
    Undecided,
}

/// Why inference couldn't satisfy a type parameter constraint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConstraintGap {
    /// The type violates the constraint. For example, functions don't support
    /// equality.
    Violated,
    /// We don't know whether the type satisfies the constraint. For example,
    /// comparison may depend on the interfaces it implements.
    Undecided,
}

/// Why inference couldn't type an infix operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OperatorGap {
    /// Name resolution couldn't identify the operator.
    Unresolved,
    /// A referenced operator has a type parameter constraint we can't apply or
    /// rule out.
    Constrained,
    /// The assembly signature doesn't give us a usable F# type for the
    /// operator.
    Signature,
}

/// What [`Gen::finish`] needs to know of a module-level binder's binding,
/// beyond its type, to decide what it publishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ModuleBinder {
    /// The binding is `inline`.
    inline: bool,
    /// Its top-level module's header carries an attribute that may reject a
    /// use from outside ([`FileFacts::in_rejecting_header`]).
    header_rejects: bool,
}

/// Infer expression and definition types in one implementation file. Use the
/// resolution for `file` and the same assembly environment `env`.
///
/// Pass [`PrecedingTypes::default`] for a file on its own. Use
/// [`crate::infer_project()`] to make types from earlier files available.
///
/// A file without a `module` or `namespace` header can declare types in an
/// implicit module. Use [`infer_named_file`] to identify them. If the file
/// reaches a type size limit, [`InferredFile::type_budget_exceeded`] explains
/// why it has no inferred types.
pub fn infer_file(
    file: &ImplFile,
    resolved: &ResolvedFile,
    env: &AssemblyEnv,
    preceding: &PrecedingTypes,
) -> InferredFile {
    infer_file_in(file, resolved, env, preceding, None)
}

/// Run [`infer_file`] with the file name from [`crate::qualified_names`]. For
/// example, a headerless `Program.fs` declares its types under the implicit
/// module `Program`. Inference can use this name if each dotted segment
/// contains only ASCII letters, digits or underscores. Explicit module and
/// namespace headers take precedence.
pub fn infer_named_file(
    file: &ImplFile,
    resolved: &ResolvedFile,
    env: &AssemblyEnv,
    preceding: &PrecedingTypes,
    name: &QualifiedNameOfFile,
) -> InferredFile {
    let anonymous_module = if is_headerless(file) {
        name.anonymous_module_segments()
    } else {
        None
    };
    infer_file_in(file, resolved, env, preceding, anonymous_module)
}

/// What [`infer_named_file`] reads of `file` before it walks it: the file's
/// declared types, cases, records and constructor names, as the
/// [`InferredFile`] of a walk that inferred nothing.
///
/// A file's inference computes everything it publishes of its declarations
/// from those declarations and the declared facts of the files before it,
/// before its walk starts, and the walk leaves them as they are
/// (`docs/resolve-what-a-request-reads-plan.md`, Stage 7a).
#[cfg(feature = "test-support")]
pub(crate) fn declared_named_file(
    file: &ImplFile,
    resolved: &ResolvedFile,
    env: &AssemblyEnv,
    preceding: &PrecedingTypes,
    name: &QualifiedNameOfFile,
) -> InferredFile {
    let anonymous_module = if is_headerless(file) {
        name.anonymous_module_segments()
    } else {
        None
    };
    let tys = session_table(env);
    FileFacts::build(file, resolved, env, &tys, preceding, anonymous_module)
        .into_inferred(finish::Walked::nothing())
}

/// [`infer_file`], with the path of the implicit module the file's contents
/// live under when it is headerless and that path is known.
fn infer_file_in(
    file: &ImplFile,
    resolved: &ResolvedFile,
    env: &AssemblyEnv,
    preceding: &PrecedingTypes,
    anonymous_module: Option<Vec<String>>,
) -> InferredFile {
    let tys = session_table(env);
    let facts = FileFacts::build(file, resolved, env, &tys, preceding, anonymous_module);
    let infer = |assumption| {
        let mut cx = Gen::new(&facts, &tys, assumption);
        let damaged = cx.walk(file);
        cx.finish(damaged)
    };
    #[cfg(feature = "test-support")]
    let runs = crate::test_support::inference_runs();
    #[cfg(not(feature = "test-support"))]
    let runs = InferenceRuns::AsNeeded;
    let walked = match runs {
        InferenceRuns::Trusting => infer(Assumption::Trusting),
        InferenceRuns::AsNeeded | InferenceRuns::Both => {
            let cautious = infer(Assumption::Cautious);
            // One that ran out of its budget says nothing of what it would
            // have done.
            let ran_out = cautious.type_budget_exceeded.is_some();
            if cautious.differs || ran_out || runs == InferenceRuns::Both {
                cautious.agreed_with(infer(Assumption::Trusting))
            } else {
                cautious
            }
        }
    };
    facts.into_inferred(walked)
}

/// Which of the two inferences (`Assumption`) to run on a file. Only tests
/// choose anything but [`Self::AsNeeded`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(feature = "test-support"),
    expect(dead_code, reason = "only tests choose the others")
)]
pub enum InferenceRuns {
    /// The cautious one, and the trusting one too if they could differ.
    AsNeeded,
    /// Both, always.
    Both,
    /// The trusting one alone. It may publish wrong answers from code that F#
    /// skipped.
    Trusting,
}

/// A file's session type table, seeded under `test-support` with the env's
/// session seed.
fn session_table(env: &AssemblyEnv) -> TyTable {
    let tys = TyTable::session();
    #[cfg(feature = "test-support")]
    {
        let (types, vars) = env.session_seed();
        let mut seeded = HashMap::default();
        for &ty in types {
            tys.import(env.types(), ty, &mut seeded);
        }
        for &v in vars {
            tys.var(TyVid(v));
        }
    }
    #[cfg(not(feature = "test-support"))]
    let _ = env;
    tys
}

/// One file's walk: its immutable facts, and the three parts of what the walk
/// accumulates, each apart so that what reads or writes which is visible at
/// every use. A binding's own state is its [`Scope`], handed to each step of
/// that binding's walk rather than held here.
struct Gen<'a> {
    /// The file's immutable facts, shared with everything that reads them.
    facts: &'a FileFacts<'a>,
    /// The unification table and the constraints over its variables.
    solver: Solver<'a>,
    /// What the walk knows of each binder it met.
    binders: BinderEnv,
    /// What the walk emits for [`Gen::finish`] to read.
    out: Emissions,
    /// What this inference assumes about code that F# may skip.
    assumption: Assumption,
    /// Whether this inference has done something that a
    /// [trusting](Assumption::Trusting) one would do differently.
    differs: bool,
}

/// What an inference assumes about code that F# may skip, when we can't tell
/// whether F# checks it ([`Gen::inside`]).
///
/// We infer each file cautiously. If that ever does something that a trusting
/// inference would do differently, we infer the file again, trustingly, and
/// publish only the answers that both give ([`finish::Walked::agreed_with`]).
///
/// Neither inference is safe alone. A trusting one lets code that F# skipped fix
/// the types of parameters. A cautious one knows less, and in some places
/// inference says more when it knows less: `int e` has type `int` even if `e`
/// is not typed, but not if `e` is known to be an `obj`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Assumption {
    /// F# may have skipped it. Nothing found inside it is published, and nothing
    /// in it fixes a type outside it.
    Cautious,
    /// F# checked it.
    Trusting,
}

impl<'a> Gen<'a> {
    fn new(facts: &'a FileFacts<'a>, tys: &'a TyTable, assumption: Assumption) -> Self {
        Gen {
            facts,
            solver: Solver::new(tys),
            binders: BinderEnv::new(),
            out: Emissions::new(),
            assumption,
            differs: false,
        }
    }

    /// The inference variable for a binder, created on first reference. A use
    /// and its binding thus share one variable regardless of which the walk
    /// reaches first — unification is order-independent.
    fn def_var(&mut self, def: DefId) -> TyVid {
        if let Some(v) = self.binders.var(def) {
            return v;
        }
        let v = self.solver.table.fresh();
        self.binders.bind_var(def, v);
        v
    }
}
