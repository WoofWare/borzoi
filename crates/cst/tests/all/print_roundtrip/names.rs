//! Exhaustive checks of the names the printer spells, beside the generator's
//! random ones: every keyword in every position a name can take, and every
//! short operator spelling in every position an operator can take.

use borzoi_print::names::{
    EntityName, EntityPath, EntityRef, ExceptionName, Ident, InfixOperator, LongIdent, Operator,
    TyparName, UnionCaseName, ValueName, ValueRef,
};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    AbstractSlot, Const, ExceptionDefn, FileContents, ForDirection, InstanceMember, InterfaceImpl,
    Member, MemberBody, MemberDefn, MemberParams, ModuleBody, NamedArg, NamedArgs, NamedType,
    ParamGroup, ParamLabel, RecordField, SelfId, SlotAccessors, SlotIndex, SlotParam, SlotParams,
    SlotSignature, Type, TypeExtension, TypeMember, TypeRepr, UnionCase, UnionField,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{DefaultVersion, Version};

type Expr = borzoi_print::tree::Expr<DefaultVersion>;
type ImplFile = borzoi_print::tree::ImplFile<DefaultVersion>;
type ModuleDecl = borzoi_print::tree::ModuleDecl<DefaultVersion>;
type LetBindings = borzoi_print::tree::LetBindings<DefaultVersion>;
type NestedModule = borzoi_print::tree::NestedModule<DefaultVersion>;
type NamedModule = borzoi_print::tree::NamedModule<DefaultVersion>;
type Args = borzoi_print::tree::Args<DefaultVersion>;
type Attribute = borzoi_print::tree::Attribute<DefaultVersion>;
type ConstructorArgs = borzoi_print::tree::ConstructorArgs<DefaultVersion>;
type TypeDefn = borzoi_print::tree::TypeDefn<DefaultVersion>;
type Pat = borzoi_print::tree::Pat<DefaultVersion>;
type BindingHead = borzoi_print::tree::BindingHead<DefaultVersion>;
type ModuleBindings = borzoi_print::tree::ModuleBindings<DefaultVersion>;

/// `group` as a module's `let`.
fn module_let(group: LetBindings) -> ModuleDecl {
    ModuleDecl::Let(ModuleBindings::new(group).expect("a module's group"))
}

use super::lower::lower_file_strict;
use super::{fcs_record_at, linear_pat, parameters, round_trips};
use crate::common::normalised_ast::normalise_fcs_dump;
use crate::common::{corpus_root, fcs_parse_had_errors, par_map};

/// Every word FCS's lexer treats as other than a plain identifier, read from
/// the pinned compiler source's `LexHelpers.fs`: each string literal from its
/// keyword table (`keywordList`, the reserved words and the internal
/// `__token_*` spellings included) through `KeywordOrIdentifierToken` (the
/// `__SOURCE_FILE__` family). Reading it rather than copying it keeps the
/// list from drifting when the corpus moves.
fn fcs_keywords() -> Vec<String> {
    let path = corpus_root().join("src/Compiler/SyntaxTree/LexHelpers.fs");
    let src =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let start = src
        .find("let private keywordList")
        .expect("LexHelpers.fs defines keywordList");
    let function = src[start..]
        .find("let KeywordOrIdentifierToken")
        .expect("LexHelpers.fs defines KeywordOrIdentifierToken")
        + start;
    let end = src[function + 1..]
        .find("\n    let ")
        .map_or(src.len(), |i| i + function + 1);
    src[start..end]
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// Words F# once reserved and later released, which lex as identifiers.
const RELEASED_WORDS: &[&str] = &[
    "atomic",
    "constructor",
    "eager",
    "functor",
    "measure",
    "method",
    "object",
    "recursive",
    "volatile",
    "land",
    "lor",
    "lxor",
    "lsl",
    "lsr",
    "asr",
];

/// Every word our lexer has a token for, read off its `#[token("…")]`
/// attributes, so a keyword the lexer gains is checked without a list here
/// changing.
fn lexer_words() -> Vec<String> {
    let src = include_str!("../../../src/lexer/mod.rs");
    src.split("#[token(\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .filter(|w| {
            w.chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        })
        .map(str::to_owned)
        .collect()
}

fn single(id: &Ident) -> LongIdent {
    LongIdent::single(id.clone())
}

fn name(id: &Ident) -> Expr {
    Expr::Name(ValueRef::single(id.clone()))
}

fn let_decl(head: BindingHead, body: Expr) -> ModuleDecl {
    module_let(LetBindings::NonRec(Box::new(super::binding(
        Vec::new(),
        false,
        head,
        body,
    ))))
}

/// A file using `id` in every position a name takes. A union case's or an
/// exception's name takes `id` only where F# admits it there; `C` stands in
/// elsewhere, with `id` its field's name.
fn name_positions(id: &Ident) -> ImplFile {
    let entity = EntityName::new(id.clone()).expect("an entity's name");
    let c = || Ident::new("C").expect("an identifier");
    let option = NamedArg {
        name: id.clone(),
        as_option: true,
        value: name(id),
    };
    let case =
        UnionCaseName::new(id.clone()).unwrap_or_else(|_| UnionCaseName::new(c()).expect("a case"));
    let exn = ExceptionName::new(id.clone())
        .unwrap_or_else(|_| ExceptionName::new(c()).expect("an exception"));
    let path = LongIdent(Vec1::new(id.clone(), vec![id.clone()]));
    let ty = Type::App {
        head: EntityRef::single(id.clone()),
        args: Vec1::new(Type::Name(EntityRef::Plain(path.clone())), Vec::new()),
    };
    let decls = vec![
        ModuleDecl::Open(EntityRef::Plain(path.clone())),
        ModuleDecl::Open(EntityRef::Global(path.clone())),
        ModuleDecl::ModuleAbbrev {
            name: id.clone(),
            target: EntityRef::Plain(path.clone()),
        },
        let_decl(
            BindingHead::Name {
                is_mutable: false,
                access: None,
                name: ValueName::Ident(id.clone()),
            },
            Expr::Name(ValueRef::Plain(path.clone())),
        ),
        module_let(LetBindings::NonRec(Box::new(super::binding(
            vec![Attribute {
                name: EntityRef::Plain(path.clone()),
                args: ConstructorArgs::List(Args::Named {
                    positional: vec![name(id)],
                    named: NamedArgs::one(id.clone(), name(id)),
                }),
            }],
            false,
            BindingHead::Function {
                access: None,
                name: ValueName::Ident(id.clone()),
                params: parameters(Vec1::new(
                    Pat::Name(ValueRef::single(id.clone())),
                    vec![Pat::Record(Vec1::new(
                        (path.clone(), Pat::Wildcard),
                        Vec::new(),
                    ))],
                )),
            },
            Expr::Sequential(
                Box::new(Expr::MethodApp {
                    func: Box::new(Expr::FieldGet {
                        expr: Box::new(name(id)),
                        field: id.clone(),
                    }),
                    args: Args::Named {
                        positional: Vec::new(),
                        named: NamedArgs::new(Vec1::new(option, Vec::new())).expect("one name"),
                    },
                }),
                Box::new(Expr::Sequential(
                    Box::new(Expr::Set {
                        target: ValueRef::Plain(path.clone()),
                        value: Box::new(Expr::Record {
                            copy: None,
                            fields: Vec1::new((path.clone(), name(id)), Vec::new()),
                        }),
                    }),
                    Box::new(Expr::For {
                        var: id.clone(),
                        from: Box::new(name(id)),
                        direction: ForDirection::To,
                        to: Box::new(Expr::Typed {
                            expr: Box::new(name(id)),
                            ty: ty.clone(),
                        }),
                        body: Box::new(Expr::Const(Const::Unit)),
                    }),
                )),
            ),
        )))),
        // A parameter binds a name once, so the name in a constructor's
        // pattern is a declaration of its own.
        let_decl(
            BindingHead::Function {
                access: None,
                name: ValueName::Ident(id.clone()),
                params: parameters(Vec1::new(
                    Pat::Ctor {
                        name: ValueRef::Plain(path.clone()),
                        exprs: Vec::new(),
                        last: Box::new(Pat::Name(ValueRef::single(id.clone()))),
                    },
                    vec![Pat::Name(ValueRef::Global(Vec2::new(
                        id.clone(),
                        id.clone(),
                        Vec::new(),
                    )))],
                )),
            },
            name(id),
        ),
        ModuleDecl::Types(Vec1::new(
            TypeDefn::new(
                Vec::new(),
                None,
                entity.clone(),
                Vec::new(),
                TypeRepr::Record {
                    fields: Vec1::new(
                        RecordField {
                            doc: None,
                            attributes: Vec::new(),
                            is_mutable: false,
                            name: id.clone(),
                            ty: ty.clone(),
                        },
                        Vec::new(),
                    ),
                    members: Vec::new(),
                },
            )
            .expect("a definition"),
            Vec::new(),
        )),
        ModuleDecl::Types(Vec1::new(
            TypeDefn::new(
                Vec::new(),
                None,
                entity.clone(),
                Vec::new(),
                TypeRepr::Union {
                    cases: Vec1::new(
                        UnionCase::new(
                            case.clone(),
                            vec![UnionField {
                                doc: None,
                                name: Some(id.clone()),
                                ty: ty.clone(),
                            }],
                        )
                        .expect("a case"),
                        Vec::new(),
                    ),
                    members: Vec::new(),
                },
            )
            .expect("a definition"),
            Vec::new(),
        )),
        ModuleDecl::Exception(
            ExceptionDefn::new(
                exn,
                vec![UnionField {
                    doc: None,
                    name: Some(id.clone()),
                    ty,
                }],
            )
            .expect("an exception"),
        ),
    ];
    // Each in a module of its own, as several declare `id` in one space,
    // which F# refuses in one list (FS0037).
    let decls = decls
        .into_iter()
        .enumerate()
        .map(|(i, d)| {
            ModuleDecl::NestedModule(NestedModule {
                doc: None,
                attributes: Vec::new(),
                access: None,
                name: EntityName::new(Ident::new(&format!("M{i}")).expect("an identifier"))
                    .expect("an entity's name"),
                body: ModuleBody::NonRec(super::one_list(vec![d])),
            })
        })
        .collect();
    ImplFile::from(FileContents::NamedModule(NamedModule {
        doc: None,
        attributes: Vec::new(),
        access: None,
        name: EntityPath(Vec1::new(entity.clone(), vec![entity.clone()])),
        body: ModuleBody::NonRec(super::one_list(vec![ModuleDecl::NestedModule(
            NestedModule {
                doc: None,
                attributes: Vec::new(),
                access: None,
                name: entity,
                body: ModuleBody::NonRec(super::one_list(decls)),
            },
        )])),
    }))
}

/// A file using `id` as a member's name, and as its self identifier's and its
/// parameter's and in its return type and body: methods of a record and
/// properties of a union, static and an instance's.
fn member_positions(id: &Ident) -> ImplFile {
    let own = Ident::new("Own of T").expect("an identifier");
    let members = |params: MemberParams<_>| {
        let member = MemberDefn {
            doc: None,
            attributes: Vec::new(),
            name: id.clone(),
            body: MemberBody::Expr {
                params,
                return_type: Some(Type::Name(EntityRef::single(id.clone()))),
                expr: name(id),
            },
        };
        let of_instance = InstanceMember {
            self_id: SelfId::Name(id.clone()),
            member: member.clone(),
        };
        (Member::Static(member), of_instance)
    };
    // The type's own, and those of an interface of the name.
    let type_members = |params: MemberParams<_>| {
        let (of_type, of_instance) = members(params);
        let interface = TypeMember::Interface(InterfaceImpl {
            interface: NamedType {
                name: EntityRef::single(id.clone()),
                args: vec![Type::Name(EntityRef::single(id.clone()))],
            },
            members: vec![of_instance.clone()],
        });
        vec![
            TypeMember::Member(of_type),
            TypeMember::Member(Member::Instance(of_instance)),
            interface,
        ]
    };
    let one = ParamGroup::Args(Vec1::new(
        Pat::Name(ValueRef::single(id.clone())),
        Vec::new(),
    ));
    let method = MemberParams::new(vec![one]).expect("one parameter");
    let record = TypeRepr::Record {
        fields: Vec1::new(
            RecordField {
                doc: None,
                attributes: Vec::new(),
                is_mutable: false,
                name: own,
                ty: Type::Name(EntityRef::single(id.clone())),
            },
            Vec::new(),
        ),
        members: type_members(method),
    };
    let case = UnionCaseName::new(Ident::new("Own").expect("an identifier")).expect("a case");
    let union = TypeRepr::Union {
        cases: Vec1::new(
            UnionCase::new(case, Vec::new()).expect("a case"),
            Vec::new(),
        ),
        members: type_members(MemberParams::none()),
    };
    let slot_param = || SlotParam {
        label: Some(ParamLabel {
            attributes: Vec::new(),
            is_optional: true,
            name: id.clone(),
        }),
        ty: Type::Name(EntityRef::single(id.clone())),
    };
    let slots = TypeRepr::Slots(Vec1::new(
        AbstractSlot {
            doc: None,
            attributes: Vec::new(),
            name: id.clone(),
            signature: SlotSignature::Method {
                params: SlotParams::new(Vec1::new(Vec1::new(slot_param(), vec![]), vec![]))
                    .expect("one parameter"),
                return_type: Type::Name(EntityRef::single(id.clone())),
            },
        },
        vec![AbstractSlot {
            doc: None,
            attributes: Vec::new(),
            name: Ident::new("Own").expect("an identifier"),
            signature: SlotSignature::Property {
                index: SlotIndex::new(vec![slot_param()]).expect("one parameter"),
                accessors: SlotAccessors::GetSet,
                ty: Type::Name(EntityRef::single(id.clone())),
            },
        }],
    ));
    let extension = |name: LongIdent| {
        let (of_type, of_instance) = members(MemberParams::none());
        let members = Vec1::new(of_type, vec![Member::Instance(of_instance)]);
        ModuleDecl::Extension(
            TypeExtension::new(EntityRef::Plain(name), Vec::new(), members)
                .expect("no type parameters"),
        )
    };
    let extensions = [
        extension(single(id)),
        extension(LongIdent(Vec1::new(id.clone(), vec![id.clone()]))),
    ];
    let decls = [("T", record), ("U", union), ("I", slots)]
        .into_iter()
        .map(|(name, repr)| {
            let name = EntityName::new(Ident::new(name).expect("an identifier"))
                .expect("an entity's name");
            let defn =
                TypeDefn::new(Vec::new(), None, name, Vec::new(), repr).expect("a definition");
            ModuleDecl::Types(Vec1::new(defn, Vec::new()))
        })
        .chain(extensions)
        .collect();
    ImplFile::from(FileContents::AnonModule(super::one_list(decls)))
}

/// A file using `t` as a type parameter and a type variable.
fn typar_positions(t: &TyparName) -> ImplFile {
    let id = Ident::new("T").expect("an identifier");
    ImplFile::from(FileContents::AnonModule(super::one_list(vec![
        ModuleDecl::Types(Vec1::new(
            TypeDefn::new(
                Vec::new(),
                None,
                EntityName::new(id).expect("an entity's name"),
                vec![t.clone()],
                TypeRepr::Abbrev(Type::Fun {
                    arg: Box::new(Type::Var(t.clone())),
                    ret: Box::new(Type::Var(t.clone())),
                }),
            )
            .expect("a definition"),
            Vec::new(),
        )),
    ])))
}

fn report(failures: Vec<String>) {
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

#[test]
fn every_keyword_round_trips_in_every_name_position() {
    let fcs = fcs_keywords();
    for expected in ["type", "params", "__token_OEND", "__SOURCE_FILE__"] {
        assert!(
            fcs.iter().any(|w| w == expected),
            "the keyword list read from LexHelpers.fs has lost {expected:?}: {fcs:?}"
        );
    }
    let mut words: Vec<String> = fcs
        .into_iter()
        .chain(RELEASED_WORDS.iter().map(|w| (*w).to_owned()))
        .chain(lexer_words())
        .collect();
    words.sort();
    words.dedup();
    let failures = par_map(words.len(), |i| {
        let w = &words[i];
        let mut why = Vec::new();
        if let Ok(id) = Ident::new(w)
            && let Err(e) = round_trips(&name_positions(&id))
        {
            why.push(format!("{w:?} as a name: {e}"));
        }
        if let Ok(id) = Ident::new(w)
            && let Err(e) = round_trips(&member_positions(&id))
        {
            why.push(format!("{w:?} as a member's name: {e}"));
        }
        if let Ok(t) = TyparName::new(w)
            && let Err(e) = round_trips(&typar_positions(&t))
        {
            why.push(format!("{w:?} as a type variable: {e}"));
        }
        why
    });
    report(failures.into_iter().flatten().collect());
}

/// Every spelling over the operator characters (and `:`, `?`) up to
/// `max_len`, the ones [`Operator::new`] accepts checked as a definition, a
/// value, an annotated value, whose parentheses are the operator's own, and, if
/// infix, between two operands.
fn every_operator_round_trips(max_len: usize) {
    const ALPHABET: &[char] = &[
        '!', '$', '%', '&', '*', '+', '-', '.', '/', '<', '=', '>', '@', '^', '|', '~', ':', '?',
    ];
    let mut spellings = vec![String::new()];
    let mut all = Vec::new();
    for _ in 0..max_len {
        spellings = spellings
            .iter()
            .flat_map(|s| ALPHABET.iter().map(move |c| format!("{s}{c}")))
            .collect();
        all.extend(spellings.iter().cloned());
    }
    let ops: Vec<Operator> = all.iter().filter_map(|s| Operator::new(s).ok()).collect();
    assert!(ops.len() > 100, "too few operators accepted: {}", ops.len());
    let a = || Expr::Name(ValueRef::single(Ident::new("a").expect("an identifier")));
    let failures = par_map(ops.len(), |i| {
        let op = &ops[i];
        let mut decls = vec![
            module_let(LetBindings::NonRec(Box::new(super::binding(
                Vec::new(),
                false,
                BindingHead::Function {
                    access: None,
                    name: ValueName::Operator(op.clone()),
                    params: parameters(Vec1::new(Pat::Wildcard, vec![Pat::Wildcard])),
                },
                a(),
            )))),
            let_decl(
                BindingHead::Pattern(linear_pat(Pat::Wildcard)),
                Expr::OpValue(op.clone()),
            ),
            let_decl(
                BindingHead::Pattern(linear_pat(Pat::Wildcard)),
                Expr::Typed {
                    expr: Box::new(Expr::OpValue(op.clone())),
                    ty: Type::Anon,
                },
            ),
        ];
        if let Some(infix) = InfixOperator::new(op.clone()) {
            decls.push(ModuleDecl::Expr(Expr::Infix {
                op: infix,
                lhs: Box::new(a()),
                rhs: Box::new(a()),
            }));
        }
        round_trips(&ImplFile::from(FileContents::AnonModule(super::one_list(
            decls,
        ))))
        .err()
        .map(|e| format!("{:?}: {e}", op.as_str()))
    });
    report(failures.into_iter().flatten().collect());
}

#[test]
fn every_operator_of_up_to_two_characters_round_trips() {
    every_operator_round_trips(2);
}

#[test]
#[ignore = "deep twin of every_operator_of_up_to_two_characters_round_trips (~4,000 FCS parses)"]
fn deep_every_operator_of_up_to_three_characters_round_trips() {
    every_operator_round_trips(3);
}

/// The operators FCS's lexer spells one by one, `.[]` and `.()<-` among them,
/// read from the rules of the pinned compiler source's `lex.fsl` that make a
/// `FUNKY_OPERATOR_NAME`.
fn bracket_operators() -> Vec<String> {
    let path = corpus_root().join("src/Compiler/lex.fsl");
    let src =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let names: Vec<String> = src
        .lines()
        .filter(|line| {
            line.trim_start().starts_with("| \".[") || line.trim_start().starts_with("| \".(")
        })
        .flat_map(|line| line.split('"').skip(1).step_by(2).map(str::to_owned))
        .collect();
    for expected in [".[]", ".[,,,]<-", ".[..,..]", ".()", ".()<-"] {
        assert!(
            names.iter().any(|n| n == expected),
            "the operators read from lex.fsl have lost {expected:?}: {names:?}"
        );
    }
    names
}

/// Every operator of up to two characters, and each longer one FCS's lexer
/// spells, with a few more. FCS's parser refuses some.
pub(super) fn operators() -> Vec<String> {
    const CHARS: &str = "!$%&*+-./:<=>?@^|~";
    const LONGER: &[&str] = &["?<-", "?>=", "?>=?", "<=?", "<?>", ">>=", ".. .."];
    let one = CHARS.chars().map(String::from);
    let two = CHARS
        .chars()
        .flat_map(|a| CHARS.chars().map(move |b| format!("{a}{b}")));
    one.chain(two)
        .chain(LONGER.iter().map(|&op| op.to_owned()))
        .chain(bracket_operators())
        .collect()
}

/// No [`Ident`] is spelled as an operator is. The normalised AST holds an
/// operator as the source spells it, so were `?` an identifier, the operator
/// of `let (?) a b = …` would read as one, and print as ``` ``?`` ```, a name
/// F# compiles as itself and not as `op_Dynamic`. Over [`operators`], wherever
/// FCS's parser takes the operator: at a function, a value, a parameter and a
/// use.
#[test]
fn no_identifier_is_spelled_as_an_operator() {
    let operators = operators();
    let lang = DefaultVersion::LANGUAGE;
    let read = par_map(operators.len(), |i| {
        // Spaces, as `(*` opens a comment.
        let op = format!("( {} )", operators[i]);
        let mut accepted = false;
        let mut why = Vec::new();
        for text in [
            format!("let {op} a b = a\n"),
            format!("let {op} = 1\n"),
            format!("let f {op} = 1\n"),
            format!("let x = {op}\n"),
        ] {
            let json = fcs_record_at(&text, lang);
            if fcs_parse_had_errors(&json) {
                continue;
            }
            accepted = true;
            if let Ok(tree) = lower_file_strict::<DefaultVersion>(&normalise_fcs_dump(&json)) {
                let printed = print_impl_file(&tree);
                if !printed.contains(&op) {
                    why.push(format!("{text}prints as {printed}"));
                }
            }
        }
        if accepted && Ident::new(&operators[i]).is_ok() {
            why.push(format!("{:?} is an identifier", operators[i]));
        }
        (accepted, why)
    });
    for op in ["+", "?", "?<-", ".[]", ".. .."] {
        let i = operators.iter().position(|o| o == op).expect("listed");
        assert!(read[i].0, "FCS's parser takes {op:?} nowhere");
    }
    report(read.into_iter().flat_map(|(_, why)| why).collect());
}
