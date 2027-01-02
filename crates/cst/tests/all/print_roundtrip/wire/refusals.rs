//! A wire for each reason a constructor of the tree refuses for, held to that
//! reason and to the value it is of.
//!
//! The table is closed over the reasons: [`every_reason`] matches each of the
//! tree's refusals by variant, so a new one does not compile until it is there,
//! and fails until a wire is refused for it.

use std::collections::BTreeSet;

use borzoi_print::doc::DocError;
use borzoi_print::names::{
    EntityRef, Ident, IdentError, LongIdent, OperatorError, PrefixOperatorError, TyparName,
    TyparNameError, ValueName,
};
use borzoi_print::tree::{DeclRefusal, NamedType, PatRefusal, WarningNumber};
use borzoi_print::version::{LanguageFeature, V4_6, Version};
use borzoi_print_wire::{Constructor, Refusal, Why};

use super::{check_bytes, decode_file, file_bytes, of_contents};

/// A wire refused for one reason.
pub struct Row {
    pub language: &'static str,
    /// The file, in [`super::schema::value`]'s notation.
    pub file: String,
    /// The value refused, after `file.`, as [`super::schema`]'s grammar names it.
    at: String,
    pub why: Refusal,
}

fn id(name: &str) -> Ident {
    Ident::new(name).expect("an identifier")
}

fn value_name(name: &str) -> ValueName {
    ValueName::Ident(id(name))
}

/// `decls` in a file with no header, refused at `at` below the file's list.
fn decls(decls: &str, at: &str, why: Refusal) -> Row {
    Row {
        language: "Preview",
        file: of_contents(&format!("(AnonModule [{decls}])")),
        at: format!("contents.AnonModule.decls{at}"),
        why,
    }
}

/// An expression that is a file's one declaration.
fn expr(expr: &str, at: &str, why: Refusal) -> Row {
    decls(
        &format!("(Expr {expr})"),
        &format!("[0].Expr.expr.{at}"),
        why,
    )
}

/// A type definition alone in a file.
fn type_defn(typars: &str, repr: &str, at: &str, why: Refusal) -> Row {
    decls(
        &format!("(Types [{{- [] - \"T\" [{typars}] {repr}}}])"),
        &format!("[0].Types.defs[0]{at}"),
        why,
    )
}

/// `[<C arg>] let x = null`, with `head` for `x`.
fn marked(arg: &str, head: &str) -> String {
    format!("(Let (NonRec {{- [{{(Plain [\"C\"]) (Value {arg})}}] false {head} Null}}))")
}

/// `let name = null`.
fn let_name(name: &str) -> String {
    format!("(Let (NonRec {{- [] false (Name false - (Ident \"{name}\")) Null}}))")
}

/// A type of one slot, `[<C "renamed">] type name`, or without the attribute.
fn slots(name: &str, renamed: Option<&str>) -> String {
    let attributes = renamed.map_or(String::new(), |r| {
        format!("{{(Plain [\"C\"]) (Value (Const (String \"{r}\")))}}")
    });
    format!(
        "(Types [{{- [{attributes}] - \"{name}\" [] (Slots [{{- [] \"M\" (Property [] Get (Name (Plain [\"t\"])))}}])}}])"
    )
}

/// The declarations' refusals.
fn declarations() -> Vec<Row> {
    use DeclRefusal::*;
    let string = |s: &str| format!("(Const (String \"{s}\"))");
    let name = |n: &str| format!("(Name false - (Ident \"{n}\"))");
    let of = Refusal::Declaration;
    let field = "{- [] false \"x\" (Name (Plain [\"t\"]))}";
    let two = |a: String, b: String| format!("{a} {b}");
    let globals = |a: &str, b: &str| {
        format!("(Namespaces [{{Global (NonRec [{a}])}} {{Global (NonRec [{b}])}}])")
    };
    let sections = |file: String, at: &str, why| Row {
        language: "Preview",
        file: of_contents(&file),
        at: format!("contents.Namespaces.sections{at}"),
        why: of(why),
    };
    // A union that implements `I<args>` for each of `args`, and an interface of
    // one slot of these parameters.
    let implements = |args: [&str; 2]| {
        let [a, b] = args.map(|args| format!("(Interface {{{{(Plain [\"I\"]) [{args}]}} []}})"));
        format!("(Union [{{- \"A\" []}}] [{a} {b}])")
    };
    let slot = |signature: &str| format!("(Slots [{{- [] \"M\" {signature}}}])");
    let method = |params: &str| slot(&format!("(Method [{params}] (Name (Plain [\"t\"])))"));
    let param = |label: &str| format!("{{{label} (Name (Plain [\"t\"]))}}");
    let (required, optional) = ("+{[] false \"x\"}", "+{[] true \"x\"}");
    let interface = LongIdent::single(id("I"));
    vec![
        Row {
            language: "Preview",
            file: "{[44 25 44] (AnonModule [])}".to_owned(),
            at: "nowarn".to_owned(),
            why: of(DuplicateWarning(WarningNumber::new(44).expect("a warning"))),
        },
        type_defn(
            "",
            &implements(["", ""]),
            "",
            of(DuplicateInterface(NamedType {
                name: EntityRef::Plain(interface.clone()),
                args: Vec::new(),
            })),
        ),
        Row {
            language: "V4_7",
            ..type_defn(
                "",
                &implements(["(Name (Plain [\"t\"]))", "(Name (Plain [\"u\"]))"]),
                "",
                of(InterfaceAtTwoTypes(EntityRef::Plain(interface))),
            )
        },
        type_defn(
            "",
            &method(&format!("[{} {}]", param(required), param(optional))),
            ".repr.Slots.slots[0].signature.Method.params",
            of(DuplicateParameter(id("x"))),
        ),
        type_defn(
            "",
            &slot(&format!(
                "(Property [{} {}] Get (Name (Plain [\"t\"])))",
                param(required),
                param(optional)
            )),
            ".repr.Slots.slots[0].signature.Property.index",
            of(DuplicateParameter(id("x"))),
        ),
        type_defn(
            "",
            &method(&format!("[{}] [{}]", param("-"), param(optional))),
            ".repr.Slots.slots[0].signature.Method.params",
            of(OptionalInCurried(id("x"))),
        ),
        decls(
            "(Extension {(Plain [\"T\"]) [\"a\" \"a\"] [(Static {- [] \"M\" (Expr [] - Null)})]})",
            "[0].Extension.extension",
            of(DuplicateTypar(
                TyparName::new("a").expect("a type variable"),
            )),
        ),
        type_defn(
            "\"a\" \"a\"",
            "(Abbrev (Var \"a\"))",
            "",
            of(DuplicateTypar(
                TyparName::new("a").expect("a type variable"),
            )),
        ),
        type_defn(
            "\"a\"",
            "(Abbrev (Name (Plain [\"t\"])))",
            "",
            of(UnusedTypar(TyparName::new("a").expect("a type variable"))),
        ),
        type_defn(
            "",
            "(Abbrev (Var \"a\"))",
            "",
            of(UndeclaredTypar(
                TyparName::new("a").expect("a type variable"),
            )),
        ),
        type_defn("", "(Abbrev Anon)", "", of(AnonymousType)),
        type_defn(
            "",
            &format!("(Record [{field} {field}] [])"),
            "",
            of(DuplicateField(id("x"))),
        ),
        type_defn(
            "",
            "(Union [{- \"A\" []} {- \"A\" []}] [])",
            "",
            of(DuplicateCase(id("A"))),
        ),
        type_defn(
            "",
            "(Union [{- \"op_Nil\" []} {- \"Empty\" []}] [])",
            "",
            of(DuplicateTester("IsEmpty".to_owned())),
        ),
        type_defn(
            "",
            "(Union [{- \"A\" []} {- \"IsA\" []}] [])",
            "",
            of(CaseNamedAsTester(id("IsA"))),
        ),
        type_defn(
            "",
            "(Union [{- \"Tags\" []}] [])",
            ".repr.Union.cases[0]",
            of(CaseNamedTags),
        ),
        type_defn(
            "",
            "(Union [{- \"A\" [{- - (Name (Plain [\"t\"]))} {- +\"Item1\" (Name (Plain [\"t\"]))}]}] [])",
            ".repr.Union.cases[0]",
            of(FieldNamedAsGenerated(id("Item1"))),
        ),
        decls(
            "(Exception {- \"E\" [{- - (Var \"a\")}]})",
            "[0].Exception.defn",
            of(UndeclaredTypar(
                TyparName::new("a").expect("a type variable"),
            )),
        ),
        decls(
            &two(let_name("x"), let_name("x")),
            "",
            of(DuplicateValue(value_name("x"))),
        ),
        decls(
            &two(marked(&string("y"), &name("x")), let_name("y")),
            "",
            of(MayDuplicateValue(value_name("y"))),
        ),
        decls(
            &two(let_name("x"), marked(&string("x"), "(Pattern Wildcard)")),
            "",
            of(WildcardMayClaimValue),
        ),
        decls(
            &two(slots("T", None), slots("T", None)),
            "",
            of(DuplicateEntity("T".to_owned())),
        ),
        decls(
            &two(slots("T", Some("U")), slots("U", None)),
            "",
            of(MayDuplicateEntity("U".to_owned())),
        ),
        decls(
            &marked("(Name (Plain [\"y\"]))", &name("x")),
            "",
            of(UnreadableName("C".to_owned())),
        ),
        decls(
            &let_name("op_Addition"),
            "",
            of(UnmodelledName(id("op_Addition"))),
        ),
        decls(
            &marked(
                &string("z"),
                "(Pattern (Tuple [(Name (Plain [\"x\"])) (Name (Plain [\"y\"]))]))",
            ),
            "[0].Let.bindings.NonRec.binding",
            of(RenamesSeveralValues),
        ),
        sections(
            "(Namespaces [{(Named [\"A\"]) (NonRec [(Expr Null)])}])".to_owned(),
            "[0]",
            ValueInNamespace,
        ),
        sections(
            globals(&slots("T", None), &slots("T", None)),
            "",
            SectionsClash("T".to_owned()),
        ),
        sections(
            globals(&slots("T", Some("U")), &slots("U", None)),
            "",
            SectionsMayClash("U".to_owned()),
        ),
    ]
}

/// The refusals of the patterns of a site, at every kind of site.
fn patterns() -> Vec<Row> {
    let twice = "(Tuple [(Name (Plain [\"x\"])) (Name (Plain [\"x\"]))])";
    let differ = "(Or (Name (Plain [\"x\"])) Wildcard)";
    let mut rows = Vec::new();
    for (pat, why) in [
        (twice, PatRefusal::BoundTwice),
        (differ, PatRefusal::SidesBindDifferently),
    ] {
        let why = Refusal::Pattern(why);
        rows.extend([
            expr(
                &format!("(Function [{{{pat} - Null}}])"),
                "Function.clauses[0].pat",
                why.clone(),
            ),
            expr(
                &format!("(Lambda [{pat}] Null)"),
                "Lambda.params",
                why.clone(),
            ),
            expr(
                &format!("(Computation Null {{[(LetBang {{{pat} Null []}})] (Yield Null)}})"),
                "Computation.body.init[0].LetBang.binding",
                why.clone(),
            ),
            type_defn(
                "",
                &member(&format!("(Expr [(Args [{pat}])] - Null)")),
                &format!("{MEMBER_BODY}.Expr.params"),
                why.clone(),
            ),
            type_defn(
                "",
                &member(&format!("(Accessors (Get {{[{pat}] - Null}}))")),
                &format!("{MEMBER_BODY}.Accessors.accessors.Get.get.index"),
                why.clone(),
            ),
            type_defn(
                "",
                &member(&format!("(Accessors (Set {{{{[] {pat}}} - Null}}))")),
                &format!("{MEMBER_BODY}.Accessors.accessors.Set.set.params"),
                why,
            ),
        ]);
    }
    rows
}

/// A union with one static member, whose body is `body`.
fn member(body: &str) -> String {
    format!("(Union [{{- \"A\" []}}] [(Member (Static {{- [] \"M\" {body}}}))])")
}

/// Where the body of [`member`] is.
const MEMBER_BODY: &str = ".repr.Union.members[0].Member.member.Static.member.body";

/// The doc comments' refusals.
fn docs() -> Vec<Row> {
    let row = |doc: &str, at: &str, why| {
        decls(
            &format!("(Exception {{+({doc}) \"E\" []}})"),
            &format!("[0].Exception.defn.doc.{at}"),
            Refusal::Doc(why),
        )
    };
    vec![
        row("Text \" \"", "Text.text", DocError::Blank),
        row("Xml \"<\r\"", "Xml.xml", DocError::Character('\r')),
        row("Text \"<a/>\"", "Text.text", DocError::ReadAsXml),
        row("Xml \"a\"", "Xml.xml", DocError::ReadAsText),
    ]
}

/// The names' refusals.
fn names() -> Vec<Row> {
    let mut rows: Vec<Row> = [
        ("", IdentError::Empty),
        ("_", IdentError::Wildcard),
        ("a`b", IdentError::Unspellable('`')),
        ("a@", IdentError::CompilerGenerated),
        ("+", IdentError::OperatorLike),
    ]
    .into_iter()
    .map(|(text, why)| {
        expr(
            &format!("(Name (Plain [\"{text}\"]))"),
            "Name.name.Plain.path.segments[0]",
            Refusal::Ident(why),
        )
    })
    .collect();
    rows.extend(
        [
            ("1", TyparNameError::NotPlain),
            ("type", TyparNameError::Keyword),
        ]
        .map(|(text, why)| {
            type_defn(
                &format!("\"{text}\""),
                "(Abbrev Anon)",
                ".typars[0]",
                Refusal::Typar(why),
            )
        }),
    );
    rows.extend(
        [
            ("", OperatorError::Empty),
            ("a", OperatorError::NotOperatorChar('a')),
            ("//", OperatorError::Reserved),
            ("~*", OperatorError::InvalidPrefix),
        ]
        .map(|(text, why)| {
            expr(
                &format!("(OpValue \"{text}\")"),
                "OpValue.op",
                Refusal::Operator(why),
            )
        }),
    );
    rows.extend(
        [
            ("?+", PrefixOperatorError::Unnamed),
            ("&", PrefixOperatorError::AddressOf),
            ("", PrefixOperatorError::NotAnOperator(OperatorError::Empty)),
            ("*", PrefixOperatorError::NotPrefix),
        ]
        .map(|(text, why)| {
            expr(
                &format!("(Prefix \"{text}\" Null)"),
                "Prefix.op",
                Refusal::PrefixOperator(why),
            )
        }),
    );
    rows
}

/// The refusals of the constructors that give no reason.
fn unexplained() -> Vec<Row> {
    use Constructor::*;
    let of = Refusal::Unexplained;
    let inline = "(NonRec {- [] true (Name false - (Ident \"x\")) Null})";
    let private = "(NonRec {- [] false (Name false +Private (Ident \"x\")) Null})";
    let function = |pat: &str| format!("(Function [{{{pat} - Null}}])");
    let mut rows = vec![
        // The first number that is no `int`.
        Row {
            language: "Preview",
            file: "{[2147483647 2147483648] (AnonModule [])}".to_owned(),
            at: "nowarn[1]".to_owned(),
            why: of(WarningNumber),
        },
        decls(
            "(Types [{- [] - \"A.B\" [] (Abbrev Anon)}])",
            "[0].Types.defs[0].name",
            of(EntityName),
        ),
        type_defn(
            "",
            "(Union [{- \"a\" []}] [])",
            ".repr.Union.cases[0].name",
            of(UnionCaseName),
        ),
        decls(
            "(Exception {- \"e\" []})",
            "[0].Exception.defn.name",
            of(ExceptionName),
        ),
        expr(
            &function("(As Wildcard (Var \"X\"))"),
            "Function.clauses[0].pat.As.alias.Var.name",
            of(VarName),
        ),
        expr("(Infix \"~-\" Null Null)", "Infix.op", of(InfixOperator)),
        expr(
            "(Typed Null (Array 0 Anon))",
            "Typed.ty.Array.rank",
            of(ArrayRank),
        ),
        expr(
            "(Typed Null (Array 33 Anon))",
            "Typed.ty.Array.rank",
            of(ArrayRank),
        ),
        expr(
            "(MethodApp Null (Named [] [{\"x\" false Null} {\"x\" true Null}]))",
            "MethodApp.args.Named.named",
            of(NamedArgs),
        ),
        expr(
            "(New {(Plain [\"T\"]) []} (List (Named [] [{\"x\" false Null} {\"x\" false Null}])))",
            "New.args.List.args.Named.named",
            of(NamedArgs),
        ),
        expr(
            &format!("(LetIn {private} Null)"),
            "LetIn.bindings",
            of(LocalBindings),
        ),
        expr(
            &format!("(Computation Null {{[(Let {private})] (Yield Null)}})"),
            "Computation.body.init[0].Let.bindings",
            of(LocalBindings),
        ),
        expr(
            "(List +(Comp {[] (Expr Null)}))",
            "List.body.Comp.comp",
            of(ListComp),
        ),
        expr(
            "(Computation Null {[] (Expr (Typed Null Anon))})",
            "Computation.body.last.Expr.expr",
            of(StmtExpr),
        ),
        expr(
            &function("(Ctor (Plain [\"A\"]) [Wildcard] Null)"),
            "Function.clauses[0].pat.Ctor.exprs[0]",
            of(ExprArg),
        ),
        expr(
            &function("(As Wildcard (Pat (Name (Plain [\"x\"]))))"),
            "Function.clauses[0].pat.As.alias.Pat.pat",
            of(AliasPat),
        ),
        expr(
            &function("(As Wildcard (Pat (List [(Name (Plain [\"|A|\"]))])))"),
            "Function.clauses[0].pat.As.alias.Pat.pat",
            of(AliasPat),
        ),
    ];
    // In a module, a `let rec` and an expression.
    let bindings = |bindings: &str, in_module: bool, in_expression: bool| {
        let at_module = decls(
            &format!("(Let {bindings})"),
            "[0].Let.bindings",
            of(ModuleBindings),
        );
        let at_expression = expr(
            &format!("(LetIn {bindings} Null)"),
            "LetIn.bindings",
            of(LocalBindings),
        );
        let at_module = in_module.then_some(at_module);
        let at_expression = in_expression.then_some(at_expression);
        at_module.into_iter().chain(at_expression)
    };
    let x = "{- [] false (Name false - (Ident \"x\")) Null}";
    let mutable = "{- [] false (Name true - (Ident \"x\")) Null}";
    let pair = "(Tuple [(Name (Plain [\"x\"])) (Name (Plain [\"y\"]))])";
    let pattern = format!("{{- [] false (Pattern {pair}) Null}}");
    let attribute =
        "(NonRec {- [{(Plain [\"A\"]) (List Empty)}] false (Name false - (Ident \"x\")) Null})";
    let plus = "{- [] false (Name false - (Operator \"+\")) Null}";
    let op_addition = "{- [] false (Name false - (Ident \"op_Addition\")) Null}";
    rows.extend(bindings(inline, true, true));
    rows.extend(bindings(&format!("(Rec [{mutable}])"), true, true));
    rows.extend(bindings(&format!("(Rec [{pattern}])"), true, true));
    rows.extend(bindings(&format!("(Rec [{x} {x}])"), true, true));
    rows.extend(bindings(
        &format!("(Rec [{plus} {op_addition}])"),
        true,
        true,
    ));
    rows.extend(bindings(attribute, false, true));
    // A recursive module, and a module inside one.
    let open = "(Open (Plain [\"x\"]))";
    let abbreviation = "(ModuleAbbrev \"A\" (Plain [\"x\"]))";
    for decls in [
        format!("(Expr Null) {open}"),
        format!("{abbreviation} {open}"),
        format!("(Expr Null) {abbreviation}"),
        format!("(Let (NonRec {mutable}))"),
        format!("(Let (NonRec {pattern}))"),
        format!("(NestedModule - [] - \"A\" (NonRec [(Expr Null) {open}]))"),
    ] {
        rows.push(Row {
            language: "Preview",
            file: of_contents(&format!("(NamedModule - [] - [\"A\"] (Rec [{decls}]))")),
            at: "contents.NamedModule.body.Rec.decls".to_owned(),
            why: of(RecDecls),
        });
    }
    rows
}

/// What a version or a context does not have: at the version before the
/// feature's, and in a list's body.
fn gates() -> Vec<Row> {
    let before = |language, body: &str, at: &str, feature| Row {
        language,
        ..expr(body, at, Refusal::Unavailable(feature))
    };
    let builder = |item: &str| format!("(Computation Null {{[{item}] (Yield Null)}})");
    let mut rows = vec![
        before(
            "V7_0",
            "(DotLambda [\"A\"])",
            "",
            LanguageFeature::AccessorFunctionShorthand,
        ),
        before(
            "V4_7",
            &builder("(LetBang {Wildcard Null [{Wildcard Null}]})"),
            "Computation.body.init[0].LetBang.binding.ands[0]",
            LanguageFeature::AndBang,
        ),
        before(
            "V7_0",
            "(Computation Null {[] (WhileBang Null {[] (Yield Null)})})",
            "Computation.body.last",
            LanguageFeature::WhileBang,
        ),
        before(
            "V7_0",
            "(List +(Comp {[] (TryWith {[] (Yield Null)} [{Wildcard - {[] (Yield Null)}}])}))",
            "List.body.Comp.comp.last",
            LanguageFeature::TryWithInSeqExpression,
        ),
        before(
            "V9_0",
            &builder("(UseBang Discard Null)"),
            "Computation.body.init[0].UseBang.name",
            LanguageFeature::UseBangBindingValueDiscard,
        ),
        before(
            "V5_0",
            "(Function [{(As Wildcard (Pat Wildcard)) - Null}])",
            "Function.clauses[0].pat.As.alias.Pat.pat",
            LanguageFeature::NonVariablePatternsToRightOfAsPatterns,
        ),
        Row {
            language: "V4_6",
            ..type_defn(
                "",
                "(Union [{- \"A\" []}] [(Member (Instance {Underscore {- [] \"M\" (Expr [] - Null)}}))])",
                ".repr.Union.members[0].Member.member.Instance.member.self_id",
                Refusal::Unavailable(LanguageFeature::SingleUnderscorePattern),
            )
        },
    ];
    let last = |stmt: &str| format!("{{[] {stmt}}}");
    let init = |item: &str| format!("{{[{item}] (Yield Null)}}");
    for (comp, at) in [
        (last("(DoBang Null)"), "last"),
        (last("(Return Null)"), "last"),
        (last("(ReturnFrom Null)"), "last"),
        (
            last("(MatchBang Null [{Wildcard - {[] (Yield Null)}}])"),
            "last",
        ),
        (last("(WhileBang Null {[] (Yield Null)})"), "last"),
        (
            init("(LetBang {Wildcard Null []})"),
            "init[0].LetBang.binding",
        ),
        (init("(UseBang Discard Null)"), "init[0]"),
    ] {
        rows.push(expr(
            &format!("(List +(Comp {comp}))"),
            &format!("List.body.Comp.comp.{at}"),
            Refusal::OnlyInBuilder,
        ));
    }
    rows
}

/// A refused file for each reason.
pub fn rows() -> Vec<Row> {
    [
        declarations(),
        patterns(),
        docs(),
        names(),
        unexplained(),
        gates(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// `reasons!` names every variant of each refusal once, in a match the compiler
/// holds to be all of them, and lists the names.
macro_rules! reasons {
    ($($module:ident: $ty:ident { $($variant:ident $(($($field:tt),*))?),* $(,)? })*) => {
        $(mod $module {
            use super::*;
            pub fn name(why: &$ty) -> String {
                match why {
                    $($ty::$variant $(($($field),*))? => {
                        concat!(stringify!($ty), "::", stringify!($variant)).to_owned()
                    })*
                }
            }
            pub const ALL: &[&str] = &[
                $(concat!(stringify!($ty), "::", stringify!($variant)),)*
            ];
        })*
        const ALL: &[&[&str]] = &[$($module::ALL),*];
    };
}

reasons! {
    decl: DeclRefusal {
        DuplicateWarning(_), DuplicateTypar(_), UnusedTypar(_), DuplicateField(_), DuplicateCase(_), CaseNamedTags,
        AnonymousType, ValueInNamespace, UndeclaredTypar(_), DuplicateTester(_),
        CaseNamedAsTester(_), FieldNamedAsGenerated(_), DuplicateValue(_), MayDuplicateValue(_),
        WildcardMayClaimValue, DuplicateEntity(_), MayDuplicateEntity(_), UnreadableName(_),
        UnmodelledName(_), DuplicateInterface(_), InterfaceAtTwoTypes(_), DuplicateParameter(_),
        OptionalInCurried(_), RenamesSeveralValues, SectionsClash(_), SectionsMayClash(_),
    }
    pat: PatRefusal { BoundTwice, SidesBindDifferently }
    ident: IdentError { Empty, Wildcard, Unspellable(_), CompilerGenerated, OperatorLike }
    doc: DocError { Blank, Character(_), ReadAsXml, ReadAsText }
    typar: TyparNameError { NotPlain, Keyword }
    operator: OperatorError { Empty, NotOperatorChar(_), Reserved, InvalidPrefix }
    prefix: PrefixOperatorError { Unnamed, AddressOf, NotAnOperator(_), NotPrefix }
    constructor: Constructor {
        WarningNumber, EntityName, UnionCaseName, ExceptionName, VarName, InfixOperator, ArrayRank, NamedArgs,
        RecDecls, ModuleBindings, LocalBindings, ListComp, StmtExpr, ExprArg, AliasPat,
    }
}

const ONLY_IN_BUILDER: &str = "OnlyInBuilder";

fn feature_name(feature: LanguageFeature) -> String {
    format!("Unavailable::{feature:?}")
}

fn name(why: &Refusal) -> String {
    match why {
        Refusal::Declaration(why) => decl::name(why),
        Refusal::Pattern(why) => pat::name(why),
        Refusal::Ident(why) => ident::name(why),
        Refusal::Doc(why) => doc::name(why),
        Refusal::Typar(why) => typar::name(why),
        Refusal::Operator(why) => operator::name(why),
        Refusal::PrefixOperator(why) => prefix::name(why),
        Refusal::Unexplained(by) => constructor::name(by),
        Refusal::Unavailable(feature) => feature_name(*feature),
        Refusal::OnlyInBuilder => ONLY_IN_BUILDER.to_owned(),
    }
}

/// Every reason a wire may be refused for.
fn every_reason() -> BTreeSet<String> {
    let mut all: BTreeSet<String> = ALL
        .iter()
        .copied()
        .flatten()
        .map(|n| (*n).to_owned())
        .collect();
    all.insert(ONLY_IN_BUILDER.to_owned());
    // Below implicit yields no construct is missing: a list's constructors
    // refuse some statements (`StmtExpr`, `ListComp`).
    let gates = V4_6::GATES.iter().map(|(feature, _)| *feature);
    all.extend(
        gates
            .filter(|f| *f != LanguageFeature::ImplicitYield)
            .map(feature_name),
    );
    all
}

#[test]
fn each_reason_refuses_a_wire_and_names_the_value() {
    let mut wrong = Vec::new();
    let mut met = BTreeSet::new();
    for Row {
        language,
        file,
        at,
        why,
    } in rows()
    {
        met.insert(name(&why));
        let bytes = file_bytes(language, &file);
        assert!(decode_file(&bytes).is_some(), "{file} is of the grammar");
        let answer = check_bytes(&bytes).unwrap_or_else(|e| panic!("{file}: {e}"));
        let found = answer.map(|f| f.print()).map_err(|e| {
            let path = e.to_string();
            let path = path.rsplit_once(" at ").map_or("", |(_, path)| path);
            let path = path.rsplit_once(" (").map_or("", |(path, _)| path);
            (path.to_owned(), e.why)
        });
        let at = format!("file.{at}");
        let wanted = Err((at.trim_end_matches('.').to_owned(), Why::Refused(why)));
        if found != wanted {
            wrong.push(format!(
                "{file} at {language}:\n  wanted {wanted:?}\n  found  {found:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(met, every_reason(), "the reasons met, and every reason");
}
