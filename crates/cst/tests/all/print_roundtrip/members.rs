//! Members of records, unions and their extensions, static and an instance's: what F# compiles
//! each to, and which parameters one may take.
//!
//! A cell of every table here is an F# text, which FCS and our parser must
//! read alike, and which the lowering turns into a tree or refuses. Three
//! things are held.
//!
//! * **What a member is** ([`PARAMS`], [`PROGRAMS`]). F# compiles a member by
//!   how its parameters are grouped, which only their parentheses say: `M (a,
//!   b)` takes two arguments, `M ((a, b))` one and `M (a) (b)` is curried, and
//!   no diagnostic tells them apart. Each parameter list, spelled several
//!   ways, lowers to the groups written beside it, and FCS compiles the text
//!   to the signature written beside it. Its printing, and that of a closed
//!   list of programs whose members read their type, each other and
//!   themselves, checks as the text does ([`super::check_level`]), at the
//!   version the comparison is made at, and checks with no error at every
//!   version. The same is held of every small argument with parentheses at
//!   any of its positions ([`argument_spellings`]), and no operator that names a
//!   member or an argument is read as an identifier of its characters.
//! * **What its head holds** ([`HEAD`]). Each slot of a member's head, from
//!   its attributes to its body, has every construct F#'s grammar admits there,
//!   in the small, and what the tree makes of it: kept, or declined for a
//!   reason of the construct's own. Over every member one or two spellings away
//!   from a plain one that FCS accepts, the lowering declines it for a reason
//!   one of its spellings has, or its printing checks as it does.
//! * **Which names its parameters may bind** ([`param_lists`]). Whatever list
//!   the tree admits, FCS's checker accepts, and the tree admits every list
//!   that spells no name twice and none F# may make up.

use std::collections::{BTreeMap, HashSet};

use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    FileContents, ImplFile, Member, MemberBody, ModuleDecl, ParamGroup, TypeMember,
};
use borzoi_print::version::{
    DefaultVersion, LanguageFeature, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0,
    V9_0, V10_0, V11_0, Version,
};

use super::check::check_text_errors;
use super::check_level::{Check, Clean, Currency, SourceKind, check, compare};
use super::head::Reading::{Declined, Kept};
use super::head::{Part, Reading, hold, printings_check};
use super::lower::{ALIAS_REFUSED, MEMBER_ALIAS, lower_file_strict, lower_file_strict_with};
use super::names::operators;
use super::{doc_comments, fcs_record_at, nowarn, round_trips};
use crate::common::normalised_ast::{NormalisedRoot, normalise_fcs_dump, normalise_parse};
use crate::common::{fcs_parse_had_errors, par_map};

/// `text` as our parser reads it at `lang`, without error.
fn our_reading(text: &str, lang: LanguageVersion) -> NormalisedRoot {
    let parse = parse_with_options(
        text,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang,
        },
    );
    assert!(parse.errors.is_empty(), "{text}: {:?}", parse.errors);
    normalise_parse(&parse)
}

/// `text` as FCS and our parser both read it at `lang`, without error.
pub(super) fn reading(text: &str, lang: LanguageVersion) -> NormalisedRoot {
    let json = fcs_record_at(text, lang);
    assert!(
        !fcs_parse_had_errors(&json),
        "FCS's parser rejects at {lang}:\n{text}"
    );
    let ours = our_reading(text, lang);
    assert_eq!(ours, normalise_fcs_dump(&json), "at {lang}:\n{text}");
    ours
}

/// `text`'s tree, which FCS and our parser both give, and which round-trips. It has the text's doc
/// comments, but for any that the tree has nowhere to put.
pub(super) fn tree_of<V: Version>(text: &str) -> ImplFile<V> {
    let lang = V::LANGUAGE;
    let nowarn = nowarn::of_record(&fcs_record_at(text, lang), text);
    let tree = lower_file_strict_with::<V>(&reading(text, lang), nowarn)
        .unwrap_or_else(|why| panic!("does not lower at {lang}: {why:?}\n{text}"));
    let tree = match text.contains("///") {
        true => doc_comments::read(&tree, &fcs_record_at(text, lang), None).file,
        false => tree,
    };
    round_trips(&tree).unwrap_or_else(|why| panic!("{why}\n--- of ---\n{text}"));
    tree
}

/// Fails with each of `texts` FCS's checker rejects at `lang`.
pub(super) fn all_check(texts: &[String], lang: LanguageVersion) {
    let failures: Vec<String> = texts
        .iter()
        .zip(check_text_errors(texts, lang))
        .filter(|(_, errors)| !errors.is_empty())
        .map(|(text, errors)| format!("{errors:?}\n{text}"))
        .collect();
    assert!(
        failures.is_empty(),
        "FCS's checker rejects {} at {lang}:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

pub(super) fn clean(text: &str) -> Clean {
    match check(text, SourceKind::File) {
        Check::Clean(clean) => clean,
        Check::Rejected(codes) => panic!("FCS's checker reports {codes:?} of:\n{text}"),
    }
}

/// Fails unless FCS's check of `text`'s printing is its check of `text`.
pub(super) fn printing_checks_as(text: &str, of_text: &Clean) -> Result<(), String> {
    let printed = print_impl_file(&tree_of::<DefaultVersion>(text));
    let verdict = compare(of_text, &check(&printed, SourceKind::File)).to_string();
    if verdict == "same" {
        Ok(())
    } else {
        Err(format!("{verdict}:\n{text}--- printed ---\n{printed}"))
    }
}

pub(super) fn report(failures: Vec<String>) {
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ---- what a member is ----

/// A group of parameters as the tree holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    /// `()`
    Unit,
    /// This many arguments.
    Args(usize),
}

/// A parameter list as spelled, the groups the tree reads it as, and what F#
/// compiles a member `M …` to with it: a property (`P:`) or a method
/// (`M:`), and the types of its arguments.
struct Param {
    text: &'static str,
    groups: &'static [Group],
    compiled: &'static str,
}

const fn param(text: &'static str, groups: &'static [Group], compiled: &'static str) -> Param {
    Param {
        text,
        groups,
        compiled,
    }
}

const PARAMS: &[Param] = {
    use Group::{Args, Unit};
    &[
        param("", &[], "P:M"),
        param("()", &[Unit], "M:M"),
        param("(())", &[Args(1)], "M:M(unit)"),
        param("((()))", &[Args(1)], "M:M(unit)"),
        param("(() : unit)", &[Args(1)], "M:M(unit)"),
        param("(a : int)", &[Args(1)], "M:M(int)"),
        param("((a : int))", &[Args(1)], "M:M(int)"),
        param("(_ : int)", &[Args(1)], "M:M(int)"),
        param("a", &[Args(1)], "M:M``1('a)"),
        param("(a)", &[Args(1)], "M:M``1('a)"),
        param("_", &[Args(1)], "M:M``1('a)"),
        param("((a : int) as b)", &[Args(1)], "M:M(int)"),
        param("(a : int, b : string)", &[Args(2)], "M:M(int,string)"),
        param("((a : int), (b : string))", &[Args(2)], "M:M(int,string)"),
        param("(a : int, _ : string)", &[Args(2)], "M:M(int,string)"),
        param("((), (a : int))", &[Args(2)], "M:M(unit,int)"),
        param("(a : int, ())", &[Args(2)], "M:M(int,unit)"),
        param(
            "(a : int, (b : string, c : int))",
            &[Args(2)],
            "M:M(int,(string*int))",
        ),
        param("((a : int, b : string))", &[Args(1)], "M:M((int*string))"),
        param(
            "(((a : int), (b : string)))",
            &[Args(1)],
            "M:M((int*string))",
        ),
        param("((a, b) : int * string)", &[Args(1)], "M:M((int*string))"),
        param(
            "((a : int, b : string) as c)",
            &[Args(1)],
            "M:M((int*string))",
        ),
        param("(((), (a : int)))", &[Args(1)], "M:M((unit*int))"),
        param(
            "(a : int) (b : string)",
            &[Args(1), Args(1)],
            "M:M(int|string)",
        ),
        param("a b", &[Args(1), Args(1)], "M:M``2('a|'a)"),
        param("() ()", &[Unit, Unit], "M:M(unit|unit)"),
        param("() (())", &[Unit, Args(1)], "M:M(unit|unit)"),
        param("() (a : int)", &[Unit, Args(1)], "M:M(unit|int)"),
        param("(a : int) ()", &[Args(1), Unit], "M:M(int|unit)"),
        param(
            "(a : int, b : string) (c : int)",
            &[Args(2), Args(1)],
            "M:M(int,string|int)",
        ),
        param(
            "(a : int) (b : string, c : int)",
            &[Args(1), Args(2)],
            "M:M(int|string,int)",
        ),
        param(
            "(a : int) ((b : string, c : int))",
            &[Args(1), Args(1)],
            "M:M(int|(string*int))",
        ),
    ]
};

/// A type's head and representation, on lines of their own as F# asks of a
/// member after them.
pub(super) const RECORD: &str = "type T =\n    { X : int }\n";
const UNION: &str = "type T =\n    | A\n    | B of int\n";
const GENERIC: &str = "type T<'t> =\n    { X : 't }\n";
/// A definition's head, and that of an extension of it after it, whose members
/// F# makes the type's own.
const EXTENDED: &str = "type T =\n    { X : int }\ntype T with\n";
/// The head of an extension whose members F# compiles to functions.
const FOREIGN: &str = "type System.Int32 with\n";

/// What opens a member of each kind, up to its name. How its parameters are
/// grouped is read alike in both, and neither's signature says which it is.
const KINDS: [&str; 2] = [STATIC, INSTANCE];
const STATIC: &str = "static member ";
const INSTANCE: &str = "member this.";

fn param_text(host: &str, kind: &str, param: &Param, returns: &str) -> String {
    format!("{host}    {kind}M {}{returns} = 1\n", param.text)
}

fn param_texts() -> Vec<(&'static Param, String)> {
    let mut texts = Vec::new();
    for host in [RECORD, UNION, GENERIC, EXTENDED] {
        for param in PARAMS {
            for returns in ["", " : int"] {
                for kind in KINDS {
                    texts.push((param, param_text(host, kind, param, returns)));
                }
            }
        }
    }
    texts
}

/// The groups of the one member in `tree`, of its one type or of an extension
/// of that.
fn groups_of<V: Version>(tree: &ImplFile<V>) -> Vec<Group> {
    let FileContents::AnonModule(decls) = &tree.contents else {
        panic!("a header: {tree:?}")
    };
    let members = decls.decls().iter().flat_map(|decl| match decl {
        ModuleDecl::Types(defs) => defs
            .as_slice()
            .iter()
            .flat_map(|d| d.repr().members())
            .flat_map(|m| match m {
                TypeMember::Member(m) => vec![m.defn()],
                TypeMember::Interface(i) => i.members.iter().map(|m| &m.member).collect(),
            })
            .collect(),
        ModuleDecl::Extension(e) => e.members().iter().map(Member::defn).collect(),
        _ => Vec::new(),
    });
    let [member] = members.collect::<Vec<_>>()[..] else {
        panic!("not one member: {tree:?}")
    };
    let MemberBody::Expr { params, .. } = &member.body else {
        panic!("accessors: {tree:?}")
    };
    params
        .groups()
        .iter()
        .map(|group| match group {
            ParamGroup::Unit => Group::Unit,
            ParamGroup::Args(args) => Group::Args(args.as_slice().len()),
        })
        .collect()
}

/// What the records of `of_text` say F# compiled `M` to, as [`Param::compiled`]
/// writes it: its signature, with `|` between curried groups, which a
/// signature alone does not tell from commas. The records name each group's
/// type variables afresh, from `'a`. The getter and the setter of a property each
/// have a signature, and there is `; ` between them.
pub(super) fn compiled(of_text: &Clean, host: &Clean) -> String {
    let members = of_text.beyond(host, Currency::Definitions);
    assert!(!members.is_empty(), "no definition beyond the type's own");
    let mut compiled: Vec<String> = members.iter().map(signature_of).collect();
    compiled.sort();
    compiled.join("; ")
}

/// What one definition compiles to, as [`compiled`] writes it.
fn signature_of(member: &serde_json::Value) -> String {
    let signature = member["Signature"].as_str().expect("a signature");
    let (kind, rest) = signature.split_once(':').expect("a kind");
    let short = |ty: &str| {
        ty.replace("Microsoft.FSharp.Core.Unit", "unit")
            .replace("System.Int32", "int")
            .replace("System.String", "string")
            .replace(' ', "")
    };
    let head = rest.split('(').next().expect("a name");
    let name = head.rsplit('.').next().expect("a name");
    if !rest.contains('(') {
        return format!("{kind}:{name}");
    }
    let groups: Vec<String> = member["Parameters"]
        .as_array()
        .expect("groups")
        .iter()
        .map(|group| {
            let args: Vec<String> = group
                .as_array()
                .expect("a group")
                .iter()
                .map(|arg| {
                    let ty = short(arg["Type"].as_str().expect("a type"));
                    if ty.contains('*') {
                        format!("({ty})")
                    } else {
                        ty
                    }
                })
                .collect();
            args.join(",")
        })
        .collect();
    format!("{kind}:{name}({})", groups.join("|"))
}

/// Each parameter list compiles as [`PARAMS`] says, and so does its printing,
/// which checks as the text does in every other currency too.
#[test]
fn a_members_parameters_compile_as_they_are_grouped() {
    let texts = param_texts();
    // An extension's is the definition it follows.
    let hosts: BTreeMap<&str, Clean> = [RECORD, UNION, GENERIC].map(|h| (h, clean(h))).into();
    let failures = par_map(texts.len(), |i| {
        let (param, text) = &texts[i];
        let host = hosts
            .iter()
            .find_map(|(h, clean)| text.starts_with(h).then_some(clean))
            .expect("a host");
        let of_text = clean(text);
        let compiled = compiled(&of_text, host);
        if compiled != param.compiled {
            return Some(format!(
                "compiles to {compiled}, not {}:\n{text}",
                param.compiled
            ));
        }
        printing_checks_as(text, &of_text).err()
    });
    report(failures.into_iter().flatten().collect());
}

/// Whole files whose members read what the tree must not lose: their type,
/// each other and themselves, before and after F# has checked the one read; a
/// return type, on the member and on its body; a function in the body, with
/// and without parentheses, which F# makes no part of a member's arity; and the
/// instance an instance member is of, by each kind of name it may have.
const PROGRAMS: &[&str] = &[
    "type T =\n    { X : int; Y : string -> int }\n    static member Empty : T = { X = 0; Y = (fun _ -> 1) }\n",
    "type T =\n    { X : int; Y : string -> int }\n    static member Empty () : T = { X = 0; Y = (fun _ -> failwith \"no\") }\n",
    "type T =\n    | A\n    | B of int\n    static member Empty = B 1\n    static member Other () = T.Empty\n",
    "type T =\n    | A\n    | B of int\n    static member First () = T.Second 1\n    static member Second (n : int) = n\n",
    "type T =\n    { X : int }\n    static member Fact (n : int) : int = if n = 0 then 1 else n * T.Fact (n - 1)\n",
    "type T =\n    { X : int }\n    static member Fact (n : int) = if n = 0 then 1 else n * T.Fact (n - 1)\n",
    "type T =\n    { X : int }\n    static member Fact (n : int) = ((if n = 0 then 1 else n * T.Fact (n - 1)) : int)\n",
    "type T =\n    { X : int }\n    static member Fact (n : int) = (if n = 0 then 1 else n * T.Fact (n - 1)) : int\n",
    "type T =\n    { X : int }\n    static member Id (a : 'a) : 'a = a\n    static member Both () = T.Id 1, T.Id \"s\"\n",
    "type T =\n    { X : int }\n    static member F () = 0\n    static member F (a : int) = \"\"\n    static member F (a : string) = 'a'\n    static member F (a : int, b : int) = 1.0\n    static member F ((a : string, b : int)) = 1L\nlet a, b, c, d, e = T.F (), T.F 1, T.F \"\", T.F (1, 2), T.F ((\"\", 2))\n",
    "type T =\n    { X : int }\n    static member op_Addition (a : T, b : T) = a\nlet f (a : T) b = a + b\n",
    "type T =\n    { X : int }\n    [<CompiledName(\"G\")>]\n    static member F (a : int) = a\nlet x = T.F 1\n",
    "type T =\n    { X : int }\n    static member Read (t : T) = t.X\n    static member Make x : T = { X = x }\n",
    "type T<'a> =\n    { X : 'a }\n    static member Make (x : 'a) : T<'a> = { X = x }\n    static member Pair (x : 'a, y : 'b) : 'a * 'b = x, y\n",
    "type T =\n    { X : int }\n    static member F = fun (z : int) -> z\n    static member G () = fun (z : int) -> z\n    static member H (a : int) = fun (z : int) -> a\n",
    "type T =\n    { X : int }\n    static member F = (fun (z : int) -> z)\n    static member G () = (fun (z : int) -> z)\n    static member H (a : int) = (fun (z : int) -> a)\n",
    "type T =\n    { X : int }\n    static member F = fun (1 | 2) -> 1\n    static member G () = fun (1 | 2) -> 1\n",
    "type T =\n    { X : int }\n    static member F = (fun (1 | 2) -> 1)\n    static member G () = (fun (1 | 2) -> 1)\n",
    "type T =\n    { X : int }\n    static member F = function | 1 -> 'a' | _ -> 'b'\n    static member G () = (function | 1 -> 'a' | _ -> 'b')\n",
    "type T =\n    { X : int }\n    static member F : int -> int = fun z -> z\n    static member G () : int -> int = fun z -> z\n",
    "type T =\n    { X : int }\n    static member F (1 | 2) = 1\n    static member G ((1 | 2), Some a) = a\n",
    "type T =\n    { X : int }\n    [<System.Obsolete(\"no\")>]\n    static member F = 1\n    [<System.Obsolete>]\n    static member G (a : int) = a\n",
    "type T =\n    { X : int }\n    static member F (a : int) =\n        let rec g x = if x = 0 then 0 else h (x - 1)\n        and h x = g x\n        g a\n    static member G = 1\n",
    "type T =\n    { X : U }\n    static member F () = U.F ()\n    static member G = 1\nand U =\n    | A\n    static member F () : int = T.F ()\nand V =\n    { Y : T }\n    static member F () : U = U.A\n",
    "module M =\n    type T =\n        { X : int }\n        static member F () = 1\n    let x = T.F ()\nlet y = M.T.F ()\n",
    "module rec M =\n    let x () = T.F ()\n    type T =\n        { X : int }\n        static member F () = 1\n",
    "type T =\n    { X : int }\n    static member ``a b`` (``c d`` : int) = ``c d``\n    static member ``type`` = 1\n",
    "[<Struct>]\ntype T =\n    { X : int }\n    static member F (t : T) = t.X\n",
    "type private T =\n    { X : int }\n    static member F (t : T) = t.X\n",
    "type T =\n    { X : int }\n    member this.Get () = this.X\n    member this.Prop = this.X\n    member t.Add (n : int) = { t with X = t.X + n }\nlet f (t : T) = (t.Add 1).Get () + t.Prop\n",
    "type T =\n    { X : int }\n    member this.Fact (n : int) : int = if n = 0 then this.X else n * this.Fact (n - 1)\n    member this.Later () = this.After 1\n    member this.After (n : int) = n\n",
    "type T =\n    { X : int }\n    member this.F () = 0\n    member this.F (a : int) = \"\"\n    member this.F (a : int, b : int) = 1.0\n    member this.F ((a : string, b : int)) = 1L\n    static member F (a : string) = 'a'\nlet f (t : T) = t.F (), t.F 1, t.F (1, 2), t.F ((\"\", 2)), T.F \"\"\n",
    "type T<'a> =\n    { X : 'a }\n    member this.Pair (y : 'b) : 'a * 'b = this.X, y\n    member this.Map (f : 'a -> 'b) : T<'b> = { X = f this.X }\nlet v = ({ X = 1 }.Pair \"\"), ({ X = 1 }.Map string).X\n",
    "type T =\n    | A\n    | B of int\n    member this.Value = match this with A -> 0 | B n -> n\n    member this.Is (other : T) = (this = other)\n    static member Zero = A.Value\n",
    "type T =\n    { X : int }\n    member this.Capture () = fun () -> this.X\n    member this.Many = [ this; { this with X = 1 } ]\n    member this.Self = this\n",
    "type T =\n    { X : int }\n    member None.F () = None.X\n    member X.G () = X.X\n    member T.H () = T.X\n",
    "[<Struct>]\ntype T =\n    { X : int }\n    member this.F (n : int) = this.X + n\n    member this.G = this.F 1\n",
    "type T =\n    { mutable X : int }\n    member this.Set (n : int) = this.X <- n\n    [<System.Obsolete>]\n    member this.Old () = this.Set 1\n",
    "type T =\n    { X : int }\n    member this.``M N`` (``a b`` : int) = ``a b``\n    member this.op_Addition (o : T) = this.X + o.X\n    member this.Item (i : int) = i\nlet f (t : T) = t.``M N`` 1 + t.Item 1\n",
    "type T =\n    { X : int }\n    member this.F () = this.G ()\n    member this.G () : U = { Y = this }\nand U =\n    { Y : T }\n    member this.H () = this.Y.F ()\n",
];

/// More of [`PROGRAMS`], whose members leave their instance unnamed, `_.M`,
/// which F# 4.6 does not have.
const UNNAMED: &[&str] = &[
    "type T =\n    { X : int }\n    member _.Get () = 1\n    member __.Other () = 2\n    member This.Upper = This.X\n    member ``a b``.Quoted = ``a b``.X\n",
    "type T =\n    { X : int }\n    member _.Same (this : int) = this\n    member this.Shadowed () = let this = 1 in this\n    member this.Matched (o : T) = match o with this -> this.X\n",
];

/// The programs F# at `lang` has.
fn programs_at(lang: LanguageVersion) -> Vec<&'static str> {
    let unnamed = lang.supports(LanguageFeature::SingleUnderscorePattern);
    let unnamed = if unnamed { UNNAMED } else { &[] };
    PROGRAMS.iter().chain(unnamed).copied().collect()
}

/// Each program's printing checks as the program does.
#[test]
fn a_program_with_members_checks_as_its_printing() {
    let programs = programs_at(DefaultVersion::LANGUAGE);
    let failures = par_map(programs.len(), |i| {
        let text = programs[i];
        printing_checks_as(text, &clean(text)).err()
    });
    report(failures.into_iter().flatten().collect());
}

/// At `V`, each parameter list lowers to its groups, and FCS's checker
/// accepts its text and its printing, and each program's.
fn members_at<V: Version>() {
    let params = param_texts();
    let of_params = par_map(params.len(), |i| {
        let (param, text) = &params[i];
        let tree = tree_of::<V>(text);
        assert_eq!(groups_of(&tree), param.groups, "{text}");
        [text.clone(), print_impl_file(&tree)]
    });
    let programs = programs_at(V::LANGUAGE);
    let of_programs = par_map(programs.len(), |i| {
        let text = programs[i];
        [text.to_owned(), print_impl_file(&tree_of::<V>(text))]
    });
    let texts: Vec<String> = of_params.into_iter().chain(of_programs).flatten().collect();
    all_check(&texts, V::LANGUAGE);
}

// ---- how an argument is spelled ----

/// Every spelling of an argument in the small: a leaf (a name F# binds, one it
/// may resolve, one the tree's variables leave out, `_`, `()` or a constant),
/// or an alias, an annotation, a pair or a constructor over leaves, or an
/// alias, an annotation or a pair with one of those inside it; with and
/// without parentheses at every position. F# reads some of those parentheses
/// and no diagnostic says which.
fn argument_spellings() -> Vec<String> {
    /// `texts` with no parentheses of their own, and with one pair.
    fn either(texts: &[String]) -> Vec<String> {
        let paren = texts.iter().map(|t| format!("({t})"));
        texts.iter().cloned().chain(paren).collect()
    }
    /// Every pattern of one node over `left` and `right`.
    fn nodes(left: &[String], right: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for l in left {
            out.push(format!("{l} : _"));
            for r in right {
                out.push(format!("{l} as {r}"));
                out.push(format!("{l}, {r}"));
            }
        }
        out
    }
    fn owned(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|&t| t.to_owned()).collect()
    }
    let ctors = |args: &[String]| args.iter().map(|a| format!("Some {a}")).collect::<Vec<_>>();

    let left = either(&owned(&["a", "Aa", "\u{101}", "_", "()", "1"]));
    let right = either(&owned(&["b", "Bb", "\u{14d}", "_", "()", "1"]));
    let mut shallow = left.clone();
    shallow.extend(ctors(&left));
    shallow.extend(nodes(&left, &right));

    let few = either(&owned(&["a", "_"]));
    let mut inner = nodes(&few, &either(&owned(&["b", "_"])));
    inner.extend(ctors(&few));
    let inner: Vec<String> = inner.iter().map(|t| format!("({t})")).collect();
    let inner: Vec<String> = either(&inner);
    let outer = either(&owned(&["c", "_"]));
    let mut deep = nodes(&inner, &outer);
    deep.extend(nodes(&outer, &inner));

    let mut spellings: Vec<String> = either(&shallow).into_iter().chain(either(&deep)).collect();
    spellings.sort();
    spellings.dedup();
    spellings
}

/// A file of the type or extension `host` opens, whose members, opened by
/// `kind` as [`KINDS`]' are, take each of the arguments it is given, in turn,
/// and give `body`.
fn members_taking(host: &str, kind: &str, body: &str) -> impl Fn(&[&String]) -> String + Sync {
    move |arguments| {
        let mut text = host.to_owned();
        for (i, argument) in arguments.iter().enumerate() {
            text += &format!("    {kind}M{i} ({argument}) = {body}\n");
        }
        text
    }
}

#[test]
fn a_static_members_argument_keeps_its_parentheses_or_is_declined() {
    reads_aliases(&arguments_kept(members_taking(RECORD, STATIC, "1")));
}

/// [`a_static_members_argument_keeps_its_parentheses_or_is_declined`], of an
/// instance member's.
#[test]
fn an_instance_members_argument_keeps_its_parentheses_or_is_declined() {
    reads_aliases(&arguments_kept(members_taking(RECORD, INSTANCE, "1")));
}

/// The same of an extension's, which F# compiles to functions.
#[test]
fn an_extensions_static_members_argument_keeps_its_parentheses_or_is_declined() {
    reads_aliases(&arguments_kept(members_taking(FOREIGN, STATIC, "1")));
}

#[test]
fn an_extensions_instance_members_argument_keeps_its_parentheses_or_is_declined() {
    reads_aliases(&arguments_kept(members_taking(FOREIGN, INSTANCE, "1")));
}

/// The same of a member whose instance has a name the arguments bind, and whose
/// body reads that name. F# refuses an argument of that name (FS0038) and
/// accepts a pattern that binds it inside one, which shadows the instance, in
/// the printing as in the text.
#[test]
fn an_argument_may_shadow_the_instance() {
    let kept = arguments_kept(members_taking(RECORD, "member a.", "a"));
    let is_kept = |s: &str| kept.iter().any(|k| k == s);
    for s in ["_", "(a, b)", "Some a", "a as b"] {
        assert!(is_kept(s), "{s} is not kept");
    }
    for s in ["a", "(a)", "a : _", "a, b"] {
        assert!(!is_kept(s), "{s} is kept");
    }
}

/// The arguments FCS accepts of a member in `file`, a file of members that take
/// the ones it is given, but for the ones the lowering declines for an alias.
/// Fails unless F# compiles each one's printing as it does the text,
/// parameters' names included.
pub(super) fn arguments_kept(file: impl Fn(&[&String]) -> String + Sync) -> Vec<String> {
    let lang = DefaultVersion::LANGUAGE;
    let spellings = argument_spellings();
    let texts: Vec<String> = spellings.iter().map(|s| file(&[s])).collect();
    let accepted: Vec<usize> = check_text_errors(&texts, lang)
        .iter()
        .enumerate()
        .filter_map(|(i, errors)| errors.is_empty().then_some(i))
        .collect();
    let lowered = par_map(accepted.len(), |i| {
        lower_file_strict::<DefaultVersion>(&our_reading(&texts[accepted[i]], lang)).map(|_| ())
    });
    let mut kept = Vec::new();
    let mut failures = Vec::new();
    for (&i, lowered) in accepted.iter().zip(lowered) {
        match lowered {
            Ok(()) => kept.push(&spellings[i]),
            Err(MEMBER_ALIAS | ALIAS_REFUSED) => {}
            Err(why) => failures.push(format!("declined for {why:?}: {}", spellings[i])),
        }
    }
    report(failures);
    report(printings_check(&kept, file));
    kept.into_iter().cloned().collect()
}

/// `kept` has the two readings of an alias, and not what neither is.
pub(super) fn reads_aliases(kept: &[String]) {
    let is_kept = |s: &str| kept.iter().any(|k| k == s);
    for s in [
        "a as b",
        "(a as b)",
        "a as (_)",
        "(a as b) : _",
        "(a), (b)",
        "(a as (b)) as c",
    ] {
        assert!(is_kept(s), "{s} is not kept");
    }
    for s in ["a as (b)", "(a as (b)) : _", "c, (a as (b))"] {
        assert!(!is_kept(s), "{s} is kept");
    }
}

// ---- a member's head, slot by slot ----

/// The slots of `static member …`, in the order they are written: those of
/// FCS's grammar (`memberCore` and `atomicPattern`, `pars.fsy`), with every
/// construct each admits in the small. How an argument's parentheses are read
/// is [`argument_spellings`]' to say, and an argument here stands for its
/// construct.
const HEAD: [Part; 7] = {
    const NOT_AN_IDENTIFIER: Reading = Declined("name: not an identifier");
    const OPERATOR: Reading = Declined("member: named by an operator");
    const ACCESS: Reading = Declined("member: access");
    const TYPARS: Reading = Declined("member: type parameters");
    const TARGET: Reading = Declined("attribute target");
    const MODIFIED: Reading = Declined("pat: access");
    [
        &[
            ("", Kept),
            ("[<System.Obsolete>] ", Kept),
            ("[<CompiledName \"G\">] ", Kept),
            ("[<System.Obsolete; CompiledName(\"G\")>] ", Kept),
            ("[<System.Obsolete>] [<CompiledName(\"G\")>] ", Kept),
            ("[<method: System.Obsolete>] ", TARGET),
            (
                "[<return: System.Diagnostics.CodeAnalysis.NotNull>] ",
                TARGET,
            ),
        ],
        &[
            ("static member ", Kept),
            ("static member inline ", Declined("member: inline")),
            ("static member private ", ACCESS),
            ("static member internal ", ACCESS),
            ("static member public ", ACCESS),
            ("member this.", Kept),
            ("member x.", Kept),
            ("member This.", Kept),
            ("member _.", Kept),
            ("member ``_``.", Kept),
            ("member __.", Kept),
            ("member ``a b``.", Kept),
            ("member ``type``.", Kept),
            ("member None.", Kept),
            ("member X0.", Kept),
            ("member T0.", Kept),
            ("member M.", Kept),
            ("member a.", Kept),
            ("member this . ", Kept),
            ("member ``global``.", Kept),
            (
                "member global.",
                Declined("member: the keyword `global` as a self identifier"),
            ),
            ("member inline this.", Declined("member: inline")),
            ("member private this.", ACCESS),
            ("member internal this.", ACCESS),
        ],
        &[
            ("M", Kept),
            ("``M``", Kept),
            ("``a b``", Kept),
            ("``type``", Kept),
            ("``M.N``", Kept),
            ("op_Addition", Kept),
            ("``_``", NOT_AN_IDENTIFIER),
            ("``a@b``", NOT_AN_IDENTIFIER),
            ("``+``", OPERATOR),
            ("(+)", OPERATOR),
            ("(?)", OPERATOR),
            ("( * )", OPERATOR),
        ],
        &[
            ("", Kept),
            ("< >", TYPARS),
            ("< .. >", TYPARS),
            ("<'a>", TYPARS),
            ("<'a, .. >", TYPARS),
            ("<'a when 'a : equality>", TYPARS),
        ],
        &[
            ("", Kept),
            (" ()", Kept),
            (" (())", Kept),
            (" a", Kept),
            (" (a : int)", Kept),
            (" (a : int, b : 'c)", Kept),
            (" ((a : int, b : 'c))", Kept),
            (" (a : int) (b : 'c)", Kept),
            (" (_ : int)", Kept),
            (" (Some a)", Kept),
            (" None", Kept),
            (" (None)", Kept),
            (" private a", MODIFIED),
            (" (private a)", MODIFIED),
            (" private None", MODIFIED),
            (" (private None)", MODIFIED),
            (" (a as b)", Kept),
            (" (a as (b))", Declined(MEMBER_ALIAS.0)),
            (" (+)", NOT_AN_IDENTIFIER),
            (" (struct (a, b))", Declined("pat: struct tuple")),
            (" (?a : int)", Declined("pat: optional")),
            (
                " ([<System.ParamArray>] a : int[])",
                Declined("pat: attributes"),
            ),
        ],
        &[
            ("", Kept),
            (" : int", Kept),
            (" : (int)", Kept),
            (" : _", Kept),
            (
                " : [<System.Diagnostics.CodeAnalysis.NotNull>] int",
                Declined("type: other"),
            ),
            (" : int -> int", Kept),
        ],
        &[
            (" = 1\n", Kept),
            (" = (1)\n", Kept),
            (" = (1 : int)\n", Kept),
            (" = 1 : int\n", Kept),
            (" = fun (1 | 2) -> 1\n", Kept),
            (" = (fun (1 | 2) -> 1)\n", Kept),
            (" =\n        let f x = x\n        f 1\n", Kept),
        ],
    ]
};

/// A type for each of `members`, which is its one member.
pub(super) fn types_of(members: &[&String]) -> String {
    members
        .iter()
        .enumerate()
        .map(|(i, member)| format!("type T{i} =\n    {{ X{i} : int }}\n    {member}"))
        .collect()
}

/// Every member one or two spellings of [`HEAD`] away from a plain one is kept
/// whole or declined for what it holds ([`hold`]).
#[test]
fn a_members_head_is_kept_whole_or_declined_for_what_it_holds() {
    hold(&HEAD, types_of);
}

/// A member of either kind an operator names, `static member (+) …`, or whose
/// argument is one, is declined: F# gives it the operator's compiled name, and
/// the tree's name is an identifier.
#[test]
fn a_member_or_argument_named_by_an_operator_is_declined() {
    let lang = DefaultVersion::LANGUAGE;
    let names = operators();
    let read = par_map(names.len(), |i| {
        // Spaces, as `(*` opens a comment.
        let op = format!("( {} )", names[i]);
        let sites = [
            format!("{op} (a : T, b : T) = a"),
            format!("{op} = 1"),
            format!("M {op} = 1"),
            format!("M (a, {op}) = 1"),
        ];
        KINDS.map(|kind| {
            sites.each_ref().map(|member| {
                let text = format!("{RECORD}    {kind}{member}\n");
                let json = fcs_record_at(&text, lang);
                if fcs_parse_had_errors(&json) {
                    return None;
                }
                let read = lower_file_strict::<DefaultVersion>(&normalise_fcs_dump(&json));
                Some(read.is_err())
            })
        })
    });
    let admitted = names
        .iter()
        .zip(&read)
        .filter(|(_, sites)| sites.as_flattened().contains(&Some(false)))
        .map(|(name, sites)| format!("({name}) is read as an identifier: {sites:?}"))
        .collect();
    report(admitted);
    for op in ["+", "?", "?<-", ".[]"] {
        let i = names.iter().position(|name| name == op).expect("listed");
        assert_eq!(read[i], [[Some(true); 4]; 2], "FCS's parser refuses {op}");
    }
}

// ---- which names its parameters may bind ----

/// Whether the tree admits each of `texts` and FCS's checker accepts it, at
/// `V`. Fails with each the tree admits and FCS refuses, and unless the tree
/// admits one and FCS refuses one.
pub(super) fn admitted_and_accepted<V: Version>(texts: &[String]) -> Vec<(bool, bool)> {
    let lang = V::LANGUAGE;
    let admitted = par_map(texts.len(), |i| {
        lower_file_strict::<V>(&our_reading(&texts[i], lang)).is_ok()
    });
    let errors = check_text_errors(texts, lang);
    let holes = (0..texts.len())
        .filter(|&i| admitted[i] && !errors[i].is_empty())
        .map(|i| format!("at {lang}, {:?}:\n{}", errors[i], texts[i]))
        .collect();
    report(holes);
    assert!(admitted.contains(&true), "the tree admits none at {lang}");
    assert!(
        errors.iter().any(|e| !e.is_empty()),
        "FCS refuses none at {lang}"
    );
    admitted
        .into_iter()
        .zip(errors.iter().map(Vec::is_empty))
        .collect()
}

/// Every list of one group of up to two of these arguments, or of two groups
/// of up to two: `()`, a name alone, bound twice in one pattern and under a
/// constructor, or-patterns whose sides bind alike and differently, and the
/// names F# makes up for a parameter that is no variable.
fn param_lists() -> Vec<String> {
    const ARGS: &[&str] = &[
        "x", "y", "_", "(_ as x)", "(Some x)", "(x | x)", "(x | _)", "_arg1", "unitVar0",
    ];
    let mut groups = vec!["()".to_owned()];
    for a in ARGS {
        groups.push(format!("({a})"));
        groups.extend(ARGS.iter().map(|b| format!("({a}, {b})")));
    }
    let two = groups
        .iter()
        .flat_map(|a| groups.iter().map(move |b| format!("{a} {b}")));
    groups.iter().cloned().chain(two).collect()
}

/// Whether `list` spells a name twice, or one F# may make up.
pub(super) fn spells_twice(list: &str) -> bool {
    ["x", "y"].iter().any(|n| {
        list.split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|word| word == n)
            .count()
            > 1
    }) || ["_arg1", "unitVar0"].iter().any(|n| list.contains(n))
}

fn params_at<V: Version>() {
    let lists = param_lists();
    // No list binds `this`, which F# refuses as an instance member's argument.
    let of_kinds: Vec<(&str, &String)> = KINDS
        .iter()
        .flat_map(|kind| lists.iter().map(move |list| (*kind, list)))
        .collect();
    let texts: Vec<String> = of_kinds
        .iter()
        .map(|(kind, list)| format!("{RECORD}    {kind}M {list} = 1\n"))
        .collect();
    let refused = of_kinds
        .iter()
        .zip(admitted_and_accepted::<V>(&texts))
        // `(x | _)` is refused for its sides (FS0018).
        .filter(|((_, list), (admitted, _))| {
            !admitted && !spells_twice(list) && !list.contains("(x | _)")
        })
        .map(|((kind, list), _)| format!("the tree refuses {kind}M {list} at {}", V::LANGUAGE))
        .collect();
    report(refused);
}

#[test]
fn no_admitted_parameter_list_is_refused_at_the_oldest_version() {
    params_at::<V4_6>();
}

#[test]
fn no_admitted_parameter_list_is_refused_at_the_newest_version() {
    params_at::<Preview>();
}

macro_rules! per_version {
    ($($module:ident: $version:ty;)*) => {$(
        mod $module {
            use super::*;

            #[test]
            fn members_read_and_check() {
                members_at::<$version>();
            }
        }
    )*};
}

per_version! {
    v4_6: V4_6;
    v4_7: V4_7;
    v5_0: V5_0;
    v6_0: V6_0;
    v7_0: V7_0;
    v8_0: V8_0;
    v9_0: V9_0;
    v10_0: V10_0;
    v11_0: V11_0;
    preview: Preview;
}
