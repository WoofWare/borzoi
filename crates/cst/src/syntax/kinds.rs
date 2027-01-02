//! [`SyntaxKind`] labels every node and token. Use [`kind_in_surface`]
//! to ask whether a kind belongs to the typed tree for an F# version,
//! or [`kind_interval`] for the full range of versions.

use crate::language_version::{LanguageFeature, LanguageVersion};
use crate::syntax::kind_feature;

/// The category of a syntax node or token. For example, in `let x = 1`
/// the binding is a [`Self::BINDING`] node and its `=` is an
/// [`Self::EQUALS_TOK`] token.
///
/// New F# syntax can add more kinds, so include a fallback when matching
/// them. For exhaustive matches over a particular language version, use
/// the corresponding [typed view](crate::syntax).
#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
// The syntax table and the rowan reference tree store kinds as u16.
// Keep the discriminants contiguous for from_raw.
#[non_exhaustive]
pub enum SyntaxKind {
    // ---- terminals (tokens) -------------------------------------------------
    /// Signed 32-bit integer such as `42`. Includes malformed numbers recovered
    /// as zero.
    INT32_LIT,

    /// Signed 8-bit integer such as `127y`.
    SBYTE_LIT,

    /// Unsigned 8-bit integer such as `255uy`.
    BYTE_LIT,

    /// Signed 16-bit integer such as `1s`.
    INT16_LIT,

    /// Unsigned 16-bit integer such as `1us`.
    UINT16_LIT,

    /// Unsigned 32-bit integer such as `1u`.
    UINT32_LIT,

    /// Signed 64-bit integer such as `1L`.
    INT64_LIT,

    /// Unsigned 64-bit integer such as `1UL`.
    UINT64_LIT,

    /// Signed native integer such as `1n`.
    INTPTR_LIT,

    /// Unsigned native integer such as `1un`.
    UINTPTR_LIT,

    /// Double-precision number such as `1.0`, `1e10` or a bit pattern ending in
    /// `LF`.
    IEEE64_LIT,

    /// Single-precision number such as `1.0f` or a bit pattern ending in `lf`.
    IEEE32_LIT,

    /// A character including its quotes and escapes, as in `'\n'`.
    CHAR_LIT,

    /// A regular string, including the original quotes and escapes.
    STRING_LIT,

    /// A verbatim string such as `@"a\b"`. Only `""` escapes a quote.
    VERBATIM_STRING_LIT,

    /// A triple-quoted string such as `"""a\b"""`. Its contents are literal.
    TRIPLE_STRING_LIT,

    /// A regular byte string such as `"abc"B`. Each decoded character must fit
    /// in one byte.
    BYTE_STRING_LIT,

    /// A verbatim byte string such as `@"abc"B`.
    VERBATIM_BYTE_STRING_LIT,

    /// A triple-quoted byte string such as `"""abc"""B`. The contents are
    /// literal even though FCS classifies it as a regular byte string.
    TRIPLE_BYTE_STRING_LIT,

    /// One of `__SOURCE_DIRECTORY__`, `__SOURCE_FILE__` or `__LINE__`. The text
    /// preserves the name before expansion.
    SOURCE_IDENTIFIER_LIT,

    /// A piece of text in an interpolated string. The braces around an embedded
    /// expression belong to the surrounding fragments.
    INTERP_STRING_FRAGMENT,

    /// A whole interpolated string such as `$"x={x}"`, with its text and the
    /// expressions in it.
    INTERP_STRING_EXPR,

    /// A number with a custom suffix, such as `123I` or `42N`.
    USER_NUM_LIT,

    /// A `System.Decimal` literal such as `1.0m` or `1e10m`.
    DECIMAL_LIT,

    /// Either `true` or `false`.
    BOOL_LIT,

    /// `(` punctuator. Used as part of the unit literal
    /// `()` = `SynConst.Unit` and the [`SyntaxKind::PAREN_EXPR`] wrapper for
    /// `( e )`.
    LPAREN_TOK,

    /// `)` punctuator. Symmetric to [`SyntaxKind::LPAREN_TOK`].
    RPAREN_TOK,

    /// An identifier. Check the original text for double backticks around
    /// quoted names.
    IDENT_TOK,

    /// `.` punctuator between segments of a dotted path (`Foo.Bar.Baz`).
    DOT_TOK,

    /// The `..` between range or slice bounds, as in `1..10` or `arr.[2..]`.
    DOT_DOT_TOK,

    /// The `...` introducing a record spread.
    DOT_DOT_DOT_TOK,

    /// `,` punctuator separating tuple elements (`1, 2, 3`).
    COMMA_TOK,

    /// The `let` or `use` that introduces a binding. Read the token text to
    /// tell which.
    LET_TOK,

    /// The `=` in a binding such as `let x = 1`.
    EQUALS_TOK,

    /// The `rec` in a recursive declaration.
    REC_TOK,

    /// The `and` between declarations in a group, as in `let rec f … and g …`.
    AND_TOK,

    /// The `inline` modifier on a binding.
    INLINE_TOK,

    /// The `mutable` modifier on a binding or field.
    MUTABLE_TOK,

    /// The `as` between patterns or before a constructor's self identifier.
    AS_TOK,

    /// The `open` at the start of an open declaration.
    OPEN_TOK,

    /// The `type` keyword, for example in `open type T`.
    TYPE_TOK,

    /// The `of` before the fields of a union case, as in `A of int * string`.
    OF_TOK,

    /// The `delegate` in `type T = delegate of int -> int`.
    DELEGATE_TOK,

    /// The `member` in a declaration such as `member this.M = …`.
    MEMBER_TOK,

    /// The `static` modifier, as in `static member M = …`.
    STATIC_TOK,

    /// The `module` in a file header or a nested module declaration.
    MODULE_TOK,

    /// The `namespace` in a namespace declaration.
    NAMESPACE_TOK,

    /// The `global` in `namespace global`.
    GLOBAL_TOK,

    /// An explicit access modifier, either `internal`, `private` or `public`.
    ACCESS_TOK,

    /// The `_` in a wildcard pattern or an inferred type.
    UNDERSCORE_TOK,

    /// The `:` before a type annotation.
    COLON_TOK,

    /// The `?` before an optional argument.
    QMARK_TOK,

    /// The `:?` in a runtime type test, as in `x :? T`.
    COLON_QMARK_TOK,

    /// The list constructor `::`.
    COLON_COLON_TOK,

    /// The `:>` in an upcast or subtype constraint.
    COLON_GREATER_TOK,

    /// The `:?>` in a checked downcast, as in `x :?> T`.
    COLON_QMARK_GREATER_TOK,

    /// The apostrophe before a type parameter, as in `'a`.
    QUOTE_TOK,

    /// The `^` before a statically resolved type parameter, as in `^T`.
    HAT_TOK,

    /// The `->` in a function type, lambda or match clause.
    RARROW_TOK,

    /// The assignment arrow in `x <- value`.
    LARROW_TOK,

    /// The `*` between components of a tuple type, as in `int * string`.
    STAR_TOK,

    /// The `if` introducing a conditional.
    IF_TOK,

    /// The `then` before the branch to take when the condition holds.
    THEN_TOK,

    /// The `else` before the alternative branch.
    ELSE_TOK,

    /// Either `elif` or `else if` on one line. In the second form the token
    /// includes any whitespace between the keywords.
    ELIF_TOK,

    /// The `fun` introducing a lambda.
    FUN_TOK,

    /// The `match` in `match value with …`.
    MATCH_TOK,

    /// The `match!` in a computation expression.
    MATCH_BANG_TOK,

    /// The `with` before match clauses, exception handlers or record updates.
    WITH_TOK,

    /// The `when` before a guard or type constraint.
    WHEN_TOK,

    /// The `or` between alternative types in a member constraint, as in
    /// `(^T or ^U)`.
    OR_TOK,

    /// The `function` introducing a pattern matching lambda.
    FUNCTION_TOK,

    /// The `null` in a pattern, expression or type.
    NULL_TOK,

    /// The `const` introducing an expression used as a static type argument.
    CONST_TOK,

    /// The `<` opening a type argument list, as in `Foo<int>`.
    LESS_TOK,

    /// The `>` closing a type argument list.
    GREATER_TOK,

    /// The `[` opening a list or index.
    LBRACK_TOK,

    /// The corresponding `]`.
    RBRACK_TOK,

    /// The `[|` opening an array expression or pattern.
    LBRACK_BAR_TOK,

    /// The `|]` closing an array expression or pattern.
    BAR_RBRACK_TOK,

    /// The `#` introducing a flexible type such as `#IDisposable`.
    HASH_TOK,

    /// The `{|` opening an anonymous record.
    LBRACE_BAR_TOK,

    /// The `|}` closing an anonymous record.
    BAR_RBRACE_TOK,

    /// A standalone `|`, for example before a match clause or in
    /// `string | null`.
    BAR_TOK,

    /// The `struct` keyword, as in `struct (x, y)`.
    STRUCT_TOK,

    /// A semicolon separating fields or expressions.
    SEMI_TOK,

    /// The `;;` separator between top-level declarations.
    SEMISEMI_TOK,

    /// Either `yield` or `return`. Read the text to tell which.
    YIELD_TOK,

    /// Either `yield!` or `return!`. Read the text to tell which.
    YIELD_BANG_TOK,

    /// The `do!` in a computation expression.
    DO_BANG_TOK,

    /// The `while` introducing a loop.
    WHILE_TOK,

    /// The `while!` in a computation expression.
    WHILE_BANG_TOK,

    /// The `for` introducing a range loop or iteration over a sequence.
    FOR_TOK,

    /// The `to` in an ascending range loop.
    TO_TOK,

    /// The `downto` in a descending range loop.
    DOWNTO_TOK,

    /// The `do` before a loop body or expression.
    DO_TOK,

    /// The explicit `done` at the end of a block.
    DONE_TOK,

    /// The `try` before an expression with exception handlers or cleanup code.
    TRY_TOK,

    /// The `finally` before cleanup code.
    FINALLY_TOK,

    /// Either `let!` or `use!`. Read the text to tell which.
    BINDER_TOK,

    /// An additional `and!` binding in a computation expression.
    AND_BANG_TOK,

    /// The `in` in a binding, loop or query.
    IN_TOK,

    /// The `{` opening a record or computation expression.
    LBRACE_TOK,

    /// The closing `}` of a record or computation expression.
    RBRACE_TOK,

    /// A typed `<@` or untyped `<@@` quotation opener.
    LQUOTE_TOK,

    /// A typed `@>` or untyped `@@>` quotation closer.
    RQUOTE_TOK,

    /// Run of spaces and tabs between tokens.
    WHITESPACE,

    /// `\n`, `\r\n`, or `\r` line terminator.
    NEWLINE,

    /// A line comment, including XML documentation that starts with `///`.
    LINE_COMMENT,

    /// `(* … *)` (nestable).
    BLOCK_COMMENT,

    /// A source mapping such as `#line 42 "file.fs"` or `# 42 "file.fs"`.
    HASH_LINE,

    /// A `#nowarn` or `#warnon` directive.
    WARN_DIRECTIVE,

    /// A `#light`, `#light "on"` or `#indent "on"` that has its line to itself. F#'s
    /// lexer skips it.
    HASH_LIGHT,

    /// The line that starts a `#if` block.
    HASH_IF,

    /// The `#else` line of a conditional block.
    HASH_ELSE,

    /// A `#elif` line, including its condition.
    HASH_ELIF,

    /// The line that ends a `#if` block.
    HASH_ENDIF,

    /// Text skipped by conditional compilation, preserved even when it contains
    /// invalid F#.
    INACTIVECODE,

    /// Input the parser could not recognise, including lexer errors.
    ERROR,

    // ---- composites (nodes) -------------------------------------------------
    /// The root of an implementation file (`.fs`).
    IMPL_FILE,

    /// The root of a signature file (`.fsi`).
    SIG_FILE,

    /// A file-level module or namespace, including the implicit module of a
    /// file with no header.
    MODULE_OR_NAMESPACE,

    /// A stand-alone expression used as a declaration.
    EXPR_DECL,

    /// An `open` declaration, including `open type T`.
    OPEN_DECL,

    /// A nested module and its declarations, as in `module M = …`.
    NESTED_MODULE_DECL,

    /// A module abbreviation, as in `module IO = System.IO`.
    MODULE_ABBREV_DECL,

    /// One `type` declaration and any further definitions joined by `and`.
    TYPE_DEFNS,

    /// One type definition, such as `type T = int`. A type extension such as
    /// `type T with member …` is one too, with the name of the type that it extends.
    /// In an implementation file the `repr` of an extension is an `ObjectModelRepr`
    /// whose `is_augmentation` is `true`, and in a signature file it has no `repr`.
    TYPE_DEFN,

    /// The tuple being extended in `type (int * int) with …`.
    TUPLE_TYPE_EXTENSION_HEAD,

    /// The right-hand side of a type abbreviation, such as `int` in
    /// `type Count = int`. It can also be a union with only one case, in
    /// `type T = A`. F# reads that as a union if no type called `A` is in scope, or
    /// if `A` is the type's own name. `type T = | A` is always a `UnionRepr`.
    TYPE_ABBREV,

    /// A list of type parameters, including any constraints inside the angle
    /// brackets.
    TYPAR_DECLS,

    /// One type parameter declaration, such as `'T`.
    TYPAR_DECL,

    /// A `when` clause with one or more constraints joined by `and`.
    TYPAR_CONSTRAINTS,

    /// One constraint on a type parameter, as in `'T : comparison`.
    TYPAR_CONSTRAINT,

    /// The type arguments in an `enum<…>` or `delegate<…>` constraint.
    CONSTRAINT_TYPE_ARGS,

    /// The record body of a type definition, as in `{ Name: string }`.
    RECORD_REPR,

    /// A field declaration such as `Name: string`.
    RECORD_FIELD_DECL,

    /// A spread in a record type definition.
    RECORD_SPREAD_DECL,

    /// The cases of a discriminated union.
    UNION_REPR,

    /// One union case with its name and any fields or explicit type.
    UNION_CASE,

    /// One field of a union case. In `A of int * string` there are two.
    UNION_CASE_FIELD,

    /// The cases of an enumeration.
    ENUM_REPR,

    /// An enumeration case and its value, as in `Red = 1`.
    ENUM_CASE,

    /// A type body containing members, including a class, struct, interface or
    /// type extension.
    OBJECT_MODEL_REPR,

    /// The body of a delegate type, as in `delegate of int -> int`.
    DELEGATE_REPR,

    /// A type defined with inline IL in FSharp.Core, as in
    /// `type byref<'T> = (# "!0&" #)`.
    INLINE_IL_REPR,

    /// A method, a constructor, or a property without `get` or `set`, as in
    /// `member x.M y = …`, `new () = …` or `member x.P = …`.
    MEMBER_DEFN,

    /// The constructor declared in a type header, as in `type Point(x, y) = …`.
    IMPLICIT_CTOR,

    /// A group of `let` or `use` bindings in a type body.
    MEMBER_LET_BINDINGS,

    /// A `do` binding in a type body.
    MEMBER_DO,

    /// A literal used as an expression.
    CONST_EXPR,

    /// The expression `null`, which isn't a `ConstExpr`.
    NULL_EXPR,

    /// A name without dots, used as an expression. An operator is a `LongIdentExpr`
    /// instead.
    IDENT_EXPR,

    /// A name with dots, such as `List.map`, or `person.Name` where `person` is a
    /// value: the syntax is the same. An operator is one too, without its
    /// parentheses, both in `(+)` and in `a + b`.
    LONG_IDENT_EXPR,

    /// An expression in parentheses, or between `begin` and `end`. The unit value
    /// `()` is a `ConstExpr` instead.
    PAREN_EXPR,

    /// Two or more expressions separated by commas.
    TUPLE_EXPR,

    /// One function application. For example, `f x y` contains two applications, with
    /// `f x` as the function of the outer one. So does `a + b`, whose function is the
    /// operator.
    APP_EXPR,

    /// The left operand and operator in `a + b`, in that order in the
    /// source tree. The typed accessors treat `+` as the function and
    /// `a` as its argument. The outer [`Self::APP_EXPR`] supplies `b`.
    INFIX_APP_EXPR,

    /// A zero-width marker before the adjacent `(` in a call such as `f(x)`.
    HIGH_PRECEDENCE_PAREN_APP_TOK,

    /// A zero-width marker before the `[` in `a[i]`. The space in `a [i]` makes
    /// the argument a list instead.
    HIGH_PRECEDENCE_BRACK_APP_TOK,

    /// Member access on something other than a name, as in `(f x).Name` or
    /// `f(x).Name`. `person.Name` is a `LongIdentExpr` instead.
    DOT_GET_EXPR,

    /// An incomplete member access ending with a dot. Only a file with an error has
    /// one.
    DOT_MISSING_EXPR,

    /// Dynamic lookup, as in `a?b`. Spaces around the question mark are
    /// allowed.
    DYNAMIC_EXPR,

    /// A member shorthand such as `_.Length`.
    DOT_LAMBDA_EXPR,

    /// An indexer with a dot, as in `arr.[i]`.
    DOT_INDEXED_GET_EXPR,

    /// An expression with explicit type arguments, such as `f<int>`.
    TYPE_APP_EXPR,

    /// A range or slice with optional bounds, as in `1..10` or `arr.[2..]`. One with
    /// a step, such as `1 .. 2 .. 10`, is two: the `lower` of the outer one is the
    /// range `1 .. 2`. The `*` in `m.[*, 1]` is one with no bounds.
    INDEX_RANGE_EXPR,

    /// An index counted from the end, such as `^1` in `arr.[^1]`.
    INDEX_FROM_END_EXPR,

    /// The address of a value, written `&x` or `&&x`.
    ADDRESS_OF_EXPR,

    /// Object construction with `new`, as in `new T(args)`. `T(args)` is an
    /// `AppExpr`.
    NEW_EXPR,

    /// An object expression, as in `{ new I with member … }`.
    OBJ_EXPR,

    /// An `upcast` with an inferred destination type.
    INFERRED_UPCAST_EXPR,

    /// A `downcast` with an inferred destination type.
    INFERRED_DOWNCAST_EXPR,

    /// An expression whose evaluation is deferred with `lazy`.
    LAZY_EXPR,

    /// A runtime assertion such as `assert (x > 0)`.
    ASSERT_EXPR,

    /// A `fixed` expression that pins a value.
    FIXED_EXPR,

    /// A runtime type test, as in `x :? T`.
    TYPE_TEST_EXPR,

    /// An upcast with an explicit type, as in `x :> T`.
    UPCAST_EXPR,

    /// A downcast with an explicit type, as in `x :?> T`.
    DOWNCAST_EXPR,

    /// A list constructed with `head :: rest`.
    CONS_EXPR,

    /// A query join expression such as `join x in xs`. The left operand
    /// includes `join`.
    JOIN_IN_EXPR,

    /// An assignment such as `x <- y` or `a.[i] <- y`. The target tells the forms
    /// apart.
    ASSIGN_EXPR,

    /// The `&` in a pattern conjunction, address or intersection type.
    AMP_TOK,

    /// The `&&` in a native pointer expression.
    AMP_AMP_TOK,

    /// A group of bindings at module level.
    LET_DECL,

    /// One binding of a `let` or a `use`, or that of a member, with its pattern,
    /// optional return annotation and body.
    BINDING,

    /// The return type annotation on a binding. No other node refers to one of these:
    /// the `return_type` of a `Binding` or a `GetSetAccessor` is the type itself.
    BINDING_RETURN_INFO,

    /// A name on its own, such as `x` in `let x = 1`. A name that starts with a
    /// capital letter, such as `None`, is a `LongIdentPat` instead.
    NAMED_PAT,

    /// A pattern that starts with a name and is more than a new variable: `Some x`,
    /// `None`, `A.B`, or the `f x` in `let f x = …` and the `this.M x` in
    /// `member this.M x = …`.
    LONG_IDENT_PAT,

    /// A complete active pattern name, including its parentheses, as in
    /// `(|Even|Odd|)` or `(|Number|_|)`.
    ACTIVE_PAT_NAME,

    /// Named arguments to a pattern, enclosed in parentheses.
    NAME_PAT_PAIRS,

    /// One named argument in a pattern such as `Case(field = x)`.
    /// The field must be a single name. Record patterns also allow
    /// qualified field names.
    NAME_PAT_PAIR,

    /// A wildcard pattern (`_`).
    WILDCARD_PAT,

    /// A pattern in parentheses.
    PAREN_PAT,

    /// A literal used as a pattern.
    CONST_PAT,

    /// The `null` pattern.
    NULL_PAT,

    /// A pattern with a type annotation, as in `(x: int)`.
    TYPED_PAT,

    /// A tuple pattern, including the struct form.
    TUPLE_PAT,

    /// A pattern with an alias, as in `Some x as value`.
    AS_PAT,

    /// A list or array pattern.
    ARRAY_OR_LIST_PAT,

    /// A pattern matching fields of a record, as in `{ Name = name }`.
    RECORD_PAT,

    /// One field in a record pattern.
    RECORD_PAT_FIELD,

    /// A pattern that tests the runtime type, as in `:? string`.
    IS_INST_PAT,

    /// A pattern that splits a list into `head :: rest`.
    LIST_CONS_PAT,

    /// All the patterns joined by `&` in `a & b & c`.
    ANDS_PAT,

    /// A choice of two patterns separated by `|`.
    OR_PAT,

    /// A pattern with attributes.
    ATTRIB_PAT,

    /// An optional argument pattern such as `?name`.
    OPTIONAL_VAL_PAT,

    /// A quotation used as a pattern.
    QUOTE_PAT,

    /// A conditional expression with an optional `else` branch.
    IF_THEN_ELSE_EXPR,

    /// A lambda such as `fun x -> x + 1`.
    FUN_EXPR,

    /// A `match` expression and its clauses.
    MATCH_EXPR,

    /// One pattern, optional `when` guard and result after `->`.
    MATCH_CLAUSE,

    /// A lambda written with `function` and pattern matching clauses.
    MATCH_LAMBDA_EXPR,

    /// A `match!` and its clauses in a computation expression.
    MATCH_BANG_EXPR,

    /// A `while … do …` loop.
    WHILE_EXPR,

    /// A `while! … do …` loop in a computation expression.
    WHILE_BANG_EXPR,

    /// Iteration over a sequence, as in `for x in xs do …`.
    FOR_EACH_EXPR,

    /// An integer loop, as in `for i = a to b do …` or
    /// `for i = a downto b do …`.
    FOR_EXPR,

    /// Either `try … with …` or `try … finally …`.
    TRY_EXPR,

    /// A sequence of expressions evaluated in order.
    SEQUENTIAL_EXPR,

    /// A typed `<@ … @>` or untyped `<@@ … @@>` code quotation.
    QUOTE_EXPR,

    /// Inline IL in an FSharp.Core expression.
    INLINE_IL_EXPR,

    /// A call through a statically resolved type parameter, as in
    /// `(^a : (static member M : ^a -> int) x)`.
    TRAIT_CALL_EXPR,

    /// A read of a list cell field, such as `xs.( :: ).0`. F# only takes this in its
    /// own library.
    LIBRARY_ONLY_FIELD_GET_EXPR,

    /// A default expression with specialised alternatives in FSharp.Core.
    STATIC_OPTIMIZATION_EXPR,

    /// One `when` clause selecting a specialised alternative.
    STATIC_OPT_WHEN_CLAUSE,

    /// A test such as `'T : int` or `'T struct` in a specialisation clause.
    STATIC_OPT_CONDITION,

    /// The braces and body of a computation expression, without the builder. So
    /// `async { … }` is an `AppExpr` of `async` to one of these. Empty braces are a
    /// `RecordExpr` instead, even in `seq { }`.
    COMPUTATION_EXPR,

    /// A record expression, including copies such as `{ old with Name = name }`.
    /// Empty braces are one too, even in `seq { }`.
    RECORD_EXPR,

    /// An anonymous record expression, as in `{| Name = name |}`.
    ANON_RECD_EXPR,

    /// A list `[ … ]` or array `[| … |]` expression, including the empty forms.
    ARRAY_OR_LIST_EXPR,

    /// A field in a record expression.
    RECORD_FIELD,

    /// A spread in a record expression, such as `...old`, which supplies fields.
    RECORD_SPREAD,

    /// A `yield`, `yield!`, `return` or `return!` and its argument, or the `-> i` in
    /// `[for i in xs -> i]`. An element without any of these, as in `[if c then 1]`,
    /// is only the expression.
    YIELD_OR_RETURN_EXPR,

    /// A `yield!` or `return!` and its argument.
    YIELD_OR_RETURN_FROM_EXPR,

    /// A `do!` and its argument.
    DO_BANG_EXPR,

    /// A `do` and its argument.
    DO_EXPR,

    /// Local bindings and their body, including `let!` and `use!` forms.
    LET_OR_USE_EXPR,

    /// A name that can have dots, such as `x` or `A.B.c`.
    ///
    /// In the source tree there is a [`Self::DOT_TOK`] between two names.
    LONG_IDENT,

    /// An expression with a type annotation, as in `(x: int)`.
    TYPED_EXPR,

    /// A named type such as `System.String`.
    LONG_IDENT_TYPE,

    /// A type inferred at a placeholder `_`.
    ANON_TYPE,

    /// A type in parentheses.
    PAREN_TYPE,

    /// A type variable such as `'a` or `^T`.
    VAR_TYPE,

    /// A function type such as `int -> string`.
    FUN_TYPE,

    /// A tuple type such as `int * string`, including the struct form.
    TUPLE_TYPE,

    /// A type application in prefix (`list<int>`) or postfix (`int list`) form. In a
    /// unit such as `float<kg m>`, the `kg m` is also one, with the `type_name` `m`.
    APP_TYPE,

    /// A qualified type whose first component is itself a type,
    /// as in `Outer<int>.Inner<string>` or `(int).Foo`. Each additional
    /// application wraps the preceding one.
    LONG_IDENT_APP_TYPE,

    /// An array type such as `int[]` or `int[,]`.
    ARRAY_TYPE,

    /// A flexible type such as `#IDisposable` or `_ :> IDisposable`.
    HASH_CONSTRAINT_TYPE,

    /// An anonymous record type, as in `{| Name: string |}`.
    ANON_RECD_TYPE,

    /// A nullable reference type, as in `string | null`.
    WITH_NULL_TYPE,

    /// A type with a trailing `when` clause of constraints.
    CONSTRAINED_TYPE,

    /// An intersection of type constraints such as `'T & #IDisposable` or
    /// `#A & #B`.
    INTERSECTION_TYPE,

    /// One field in an anonymous record type.
    ANON_RECD_TYPE_FIELD,

    /// The `[<` opening an attribute list.
    LBRACK_LESS_TOK,

    /// The `>]` closing an attribute list.
    GREATER_RBRACK_TOK,

    /// One attribute with its name, optional target and argument.
    ATTRIBUTE,

    /// A prefix such as `assembly:` specifying where an attribute applies.
    ATTRIBUTE_TARGET,

    /// All the attributes inside one pair of `[< … >]` delimiters.
    ATTRIBUTE_LIST,

    // ---- Member keywords ----
    /// The `abstract` in a member declaration.
    ABSTRACT_TOK,

    /// The `override` introducing a replacement implementation.
    OVERRIDE_TOK,

    /// The `default` introducing a default implementation.
    DEFAULT_TOK,

    /// The `inherit` before a base type.
    INHERIT_TOK,

    /// The `val` introducing a field or signature.
    VAL_TOK,

    /// The `interface` in an interface declaration or implementation.
    INTERFACE_TOK,

    /// The `class` in `type T = class … end`.
    CLASS_TOK,

    /// The `begin` opening an explicit block.
    BEGIN_TOK,

    /// The `end` closing an explicit block or type body.
    END_TOK,

    /// The `new` introducing a constructor or constructor call.
    NEW_TOK,

    /// The `upcast` before an expression.
    UPCAST_TOK,

    /// The `downcast` before an expression.
    DOWNCAST_TOK,

    /// The `lazy` before a deferred expression.
    LAZY_TOK,

    /// The `assert` before a runtime check.
    ASSERT_TOK,

    /// The `fixed` before a value to pin.
    FIXED_TOK,

    // ---- Member declarations ----
    /// An explicit field such as `val mutable Count: int`.
    VAL_FIELD,

    /// A base type with optional constructor arguments.
    INHERIT_MEMBER,

    /// An interface implementation such as `interface I with …`.
    INTERFACE_IMPL,

    /// An abstract member in an implementation file. In a signature file it is a
    /// `MemberSig`.
    ABSTRACT_SLOT,

    /// A member declaration in a signature file, or in a constraint such as
    /// `^T : (member M : int)`.
    MEMBER_SIG,

    /// A property with generated accessors, as in
    /// `member val X = 0 with get, set`.
    AUTO_PROPERTY,

    /// The word `get` in a property declaration.
    GET_TOK,

    /// The word `set` in a property declaration.
    SET_TOK,

    /// A property with explicit accessor bodies, as in `member x.P with get () = …`.
    GET_SET_MEMBER,

    /// One getter or setter of a property.
    GET_SET_ACCESSOR,

    /// The name and type of a value or member, with any parameters and
    /// constraints.
    VAL_SIG,

    /// A `val` declaration in a signature file.
    VAL_DECL,

    // ---- Exceptions and standalone attributes ----
    /// The `exception` at the start of a declaration.
    EXCEPTION_TOK,

    /// An exception declaration such as `exception E of int`.
    EXCEPTION_DEFN,

    /// Attributes that stand alone as a declaration, such as `[<assembly: A>]` before
    /// `do ()`.
    ATTRIBUTES_DECL,

    // ---- Units of measure and static arguments ----
    /// A unit raised to a power in a type, as in `float<m^2>`.
    MEASURE_POWER_TYPE,

    /// The `^` or `^-` before a unit's exponent.
    MEASURE_POWER_OP_TOK,

    /// A division sign, for example in the exponent `m^(1/2)`.
    SLASH_TOK,

    /// A separate minus sign before an exponent, as in `m^(- 2)`.
    MINUS_TOK,

    /// An integer exponent, such as `2` in `m^2`.
    RATIONAL_CONST_INTEGER,

    /// A fractional exponent such as `1/2`.
    RATIONAL_CONST_RATIONAL,

    /// An exponent negated by a separate minus sign.
    RATIONAL_CONST_NEGATE,

    /// An exponent in parentheses.
    RATIONAL_CONST_PAREN,

    /// A literal supplied to a type provider, as in `T<42>`, or the `1` in a unit
    /// such as `float<1/s>`.
    STATIC_CONST_TYPE,

    /// An expression supplied to a type provider using `const`.
    STATIC_CONST_EXPR_TYPE,

    /// A named argument to a type provider, as in `T<N=42>`.
    STATIC_CONST_NAMED_TYPE,

    /// The `null` argument to a type provider.
    STATIC_CONST_NULL_TYPE,

    // ---- Signature types ----
    /// A parameter in a function type that has a name, a `?` or attributes, as in
    /// `val f : x: int -> int`. A return type with attributes is one too.
    SIGNATURE_PARAMETER_TYPE,

    /// Reserved for signatures with trailing constraints. Look for
    /// [`Self::CONSTRAINED_TYPE`] in a parsed tree.
    WITH_GLOBAL_CONSTRAINTS_TYPE,

    // -- unit-of-measure annotated literals (`SynConst.Measure`) --
    /// A number with a unit of measure, as in `1.0<m>`.
    MEASURE_LIT_EXPR,

    /// A number with a unit of measure used as a pattern.
    MEASURE_LIT_PAT,

    /// One or more units written side by side, as in `1.0<kg m s>`. The `m` of
    /// `1.0<m>` is in one of these too.
    MEASURE_SEQ,

    /// A named unit such as `m` or `SI.metre` after a number. The units of a type are
    /// types instead: the `m` of `float<m>` is a `LongIdentType`, the `m/s` of
    /// `float<m/s>` a `TupleType`, and the `kg m` of `float<kg m>` an `AppType`.
    MEASURE_NAMED,

    /// Two units multiplied with `*`.
    MEASURE_PRODUCT,

    /// A quotient such as `m / s` or a reciprocal such as `/s`.
    MEASURE_DIVIDE,

    /// A unit raised to a power, as in `m^2`.
    MEASURE_POWER,

    /// The dimensionless unit `1`.
    MEASURE_ONE,

    /// A placeholder for an inferred unit (`<_>`).
    MEASURE_ANON,

    /// A unit variable such as `'u`.
    MEASURE_VAR,

    /// A unit expression in parentheses.
    MEASURE_PAREN,

    // -- extern DllImport prototypes (FCS's `cPrototype`, `pars.fsy:3186`) --
    /// The `extern` in an imported function declaration.
    EXTERN_TOK,

    /// The `void` in a C type in an `extern` declaration.
    VOID_TOK,

    /// A function signature declared with `extern`.
    EXTERN_DECL,

    /// The return type of an imported function.
    EXTERN_RET,

    /// One argument in an `extern` declaration.
    EXTERN_ARG,

    /// A directive such as `#load "a.fs"` or `#I "/tmp"` that forms a declaration.
    /// The tree doesn't have `#nowarn`, `#warnon` or `#if`, and it has `#light` and `#line` only
    /// in a few unusual forms.
    HASH_DIRECTIVE_DECL,

    /// A constraint written as a type alone, as in `when IFoo<'T>`.
    SELF_CONSTRAINT,

    /// A type parameter used as an expression, as in `'T.Member`.
    TYPAR_EXPR,

    /// Sentinel last variant. Never appears in a tree; exists so
    /// [`SyntaxKind::from_raw`] can range-check.
    #[doc(hidden)]
    __LAST,
}

impl SyntaxKind {
    /// Round-trip a `u16` written by rowan back into a [`SyntaxKind`], or
    /// `None` if the value is outside the enum range.
    pub fn from_raw(raw: u16) -> Option<Self> {
        if raw < SyntaxKind::__LAST as u16 {
            // SAFETY: every value below `__LAST` is a valid `SyntaxKind`
            // discriminant by construction (no explicit values, no gaps).
            Some(unsafe { std::mem::transmute::<u16, SyntaxKind>(raw) })
        } else {
            None
        }
    }

    /// Whether the parser skips this token while preserving its text
    /// in the tree. This includes whitespace, comments, conditional
    /// directives, inactive code and line and warning directives.
    pub fn is_trivia(self) -> bool {
        matches!(
            self,
            SyntaxKind::WHITESPACE
                | SyntaxKind::NEWLINE
                | SyntaxKind::LINE_COMMENT
                | SyntaxKind::BLOCK_COMMENT
                | SyntaxKind::HASH_LINE
                | SyntaxKind::WARN_DIRECTIVE
                | SyntaxKind::HASH_LIGHT
                | SyntaxKind::HASH_IF
                | SyntaxKind::HASH_ELSE
                | SyntaxKind::HASH_ELIF
                | SyntaxKind::HASH_ENDIF
                | SyntaxKind::INACTIVECODE
        )
    }
}

/// The language versions whose typed trees can contain a given kind.
/// The interval includes its start and excludes its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindInterval {
    /// First version to include the kind. `None` means the kind was
    /// already available at the start of the supported range.
    pub introduced: Option<LanguageVersion>,
    /// First version to exclude the kind again, if any.
    pub removed: Option<LanguageVersion>,
}

impl KindInterval {
    /// The kind is available in every supported version.
    pub const ALWAYS: KindInterval = KindInterval {
        introduced: None,
        removed: None,
    };
}

/// Which language versions include `kind` in their typed tree.
pub fn kind_interval(kind: SyntaxKind) -> KindInterval {
    KindInterval {
        introduced: kind_feature(kind).map(LanguageFeature::introduced),
        removed: None,
    }
}

/// Whether the typed tree for `lang` includes `kind`. A parse can
/// still contain newer syntax and report a version error.
pub fn kind_in_surface(kind: SyntaxKind, lang: LanguageVersion) -> bool {
    let interval = kind_interval(kind);
    interval
        .introduced
        .is_none_or(|introduced| lang >= introduced)
        && interval.removed.is_none_or(|removed| lang < removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::DEFERRED_KIND_FEATURES;

    /// Every discriminant below the `__LAST` sentinel must round-trip
    /// through [`SyntaxKind::from_raw`] back to the same `u16` — this is the
    /// invariant the `transmute` in `from_raw` relies on (no explicit
    /// discriminants, no gaps). Adding variants anywhere before `__LAST`
    /// keeps it holding; this test fails loudly if a future edit breaks it.
    #[test]
    fn from_raw_round_trips_every_kind() {
        for raw in 0..(SyntaxKind::__LAST as u16) {
            let kind = SyntaxKind::from_raw(raw)
                .unwrap_or_else(|| panic!("from_raw({raw}) returned None below __LAST"));
            assert_eq!(kind as u16, raw, "discriminant mismatch for {kind:?}");
        }
    }

    /// Values at or beyond the sentinel are rejected.
    #[test]
    fn from_raw_rejects_out_of_range() {
        assert_eq!(SyntaxKind::from_raw(SyntaxKind::__LAST as u16), None);
        assert_eq!(SyntaxKind::from_raw(u16::MAX), None);
    }

    /// The directive / inactive-code kinds added for the full-trivia driver
    /// mode are classified as trivia, alongside whitespace / comments.
    #[test]
    fn directive_trivia_kinds_are_trivia() {
        assert!(SyntaxKind::HASH_LINE.is_trivia());
        assert!(SyntaxKind::WARN_DIRECTIVE.is_trivia());
        assert!(SyntaxKind::HASH_LIGHT.is_trivia());
        assert!(SyntaxKind::HASH_IF.is_trivia());
        assert!(SyntaxKind::HASH_ELSE.is_trivia());
        assert!(SyntaxKind::HASH_ELIF.is_trivia());
        assert!(SyntaxKind::HASH_ENDIF.is_trivia());
        assert!(SyntaxKind::INACTIVECODE.is_trivia());
    }

    #[test]
    fn non_trivia_kind_is_not_trivia() {
        assert!(!SyntaxKind::INT32_LIT.is_trivia());
        assert!(!SyntaxKind::HASH_TOK.is_trivia());
    }

    /// The live `Kind` rows give the kinds the parser gates today their FCS
    /// versions, and everything else is present since before the floor.
    #[test]
    fn interval_table_matches_fcs() {
        for (kind, introduced) in [
            (SyntaxKind::INTERP_STRING_EXPR, LanguageVersion::V5_0),
            (SyntaxKind::DOT_LAMBDA_EXPR, LanguageVersion::V8_0),
            (SyntaxKind::WHILE_BANG_EXPR, LanguageVersion::V8_0),
            (SyntaxKind::INTERSECTION_TYPE, LanguageVersion::V8_0),
            (SyntaxKind::WITH_NULL_TYPE, LanguageVersion::V9_0),
            (SyntaxKind::INDEX_FROM_END_EXPR, LanguageVersion::Preview),
        ] {
            assert_eq!(
                kind_interval(kind),
                KindInterval {
                    introduced: Some(introduced),
                    removed: None,
                },
                "{kind:?}",
            );
        }
        // A sample of kinds across the token / type / expression layers all
        // predate the floor, so they are ALWAYS in surface.
        for kind in [
            SyntaxKind::INT32_LIT,
            SyntaxKind::LONG_IDENT_TYPE,
            SyntaxKind::IF_THEN_ELSE_EXPR,
            SyntaxKind::TUPLE_TYPE,
        ] {
            assert_eq!(kind_interval(kind), KindInterval::ALWAYS, "{kind:?}");
        }
    }

    /// `kind_in_surface` honours the interval bounds: nullness is out of surface
    /// below 9.0 and in at 9.0 and above; an always-present kind is in surface at
    /// every version including the floor.
    #[test]
    fn kind_in_surface_honours_intervals() {
        use LanguageVersion::*;
        for v in [V4_6, V7_0, V8_0] {
            assert!(
                !kind_in_surface(SyntaxKind::WITH_NULL_TYPE, v),
                "{v} should exclude nullness",
            );
        }
        for v in [V9_0, V10_0, V11_0, Preview] {
            assert!(
                kind_in_surface(SyntaxKind::WITH_NULL_TYPE, v),
                "{v} should include nullness",
            );
        }
        let mut all = LanguageVersion::NUMBERED.to_vec();
        all.push(Preview);
        for v in all {
            assert!(kind_in_surface(SyntaxKind::INT32_LIT, v), "{v}");
        }
    }

    /// A deferred `Kind` row records the feature that introduced its kind but
    /// gives it no interval: the kind is in surface even at the floor until
    /// the row goes live. (Every `Kind` row is live today, so this holds
    /// vacuously until one is deferred.)
    #[test]
    fn deferred_kinds_are_always_in_surface() {
        for &(kind, _) in &DEFERRED_KIND_FEATURES {
            assert_eq!(kind_interval(kind), KindInterval::ALWAYS, "{kind:?}");
            assert!(kind_in_surface(kind, LanguageVersion::MIN), "{kind:?}");
        }
    }
}
