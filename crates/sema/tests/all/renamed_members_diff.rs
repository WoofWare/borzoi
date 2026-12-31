//! Properties and literals of a library that `[<CompiledName>]` renames,
//! compared with F#.
//!
//! ```fsharp
//! type T() =
//!     [<CompiledName("Shared")>]
//!     static member First = 1
//!
//!     [<CompiledName("Shared")>]
//!     static member Second = "s"
//! ```
//!
//! The compiled property is `Shared`, and F# code uses `First` and `Second`.
//! What the metadata says of it can be of either. So borzoi gives no answer for
//! a renamed member, under its F# name or its compiled one, and mustn't take an
//! older or an inherited member of the name instead.
//!
//! Each test writes a library that crosses the ways to define such a member,
//! and uses every name of it, in its DLL and in its reference assembly. `First`
//! is `O` there, `Second` is `P` and `Shared` is `S`. An older type or module
//! has these names too. So has it `Q`, which the newer one has as well, renamed
//! nowhere, and `R`, which it doesn't: borzoi has to answer for both.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use borzoi_assembly::{Ecma335Assembly, Member, Obsolete, Primitive, TypeRef};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange, TextSize};
use borzoi_sema::{
    AssemblyEnv, PrecedingTypes, ProjectItems, Resolution, SyntaxRecovery, infer_file, resolve_file,
};

use crate::common::{
    build_with_reference_assembly, ensure_system_runtime_dll, fixture_file, fsharp_core_bytes,
    invoke_fcs_dump_with_refs, parse_fcs_uses,
};

/// The type of a member here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ty {
    Int,
    Text,
    Decimal,
    Char,
    Byte,
}

impl Ty {
    fn name(self) -> &'static str {
        match self {
            Ty::Int => "int",
            Ty::Text => "string",
            Ty::Decimal => "decimal",
            Ty::Char => "char",
            Ty::Byte => "byte",
        }
    }

    fn value(self) -> &'static str {
        match self {
            Ty::Int => "1",
            Ty::Text => "\"s\"",
            Ty::Decimal => "1.5M",
            Ty::Char => "'q'",
            Ty::Byte => "4uy",
        }
    }

    fn matches(self, ty: &TypeRef) -> bool {
        match self {
            Ty::Int => *ty == TypeRef::Primitive(Primitive::I4),
            Ty::Text => *ty == TypeRef::Primitive(Primitive::String),
            Ty::Char => *ty == TypeRef::Primitive(Primitive::Char),
            Ty::Byte => *ty == TypeRef::Primitive(Primitive::U1),
            Ty::Decimal => {
                matches!(ty, TypeRef::Named { name, .. } if name == "Decimal")
            }
        }
    }
}

/// What a library declares under one F# name.
#[derive(Clone, Copy, Debug)]
struct Declared {
    ty: Ty,
    renamed: bool,
    /// Whether it is `[<Obsolete("old")>]`.
    obsolete: bool,
}

/// A library being written, and what it declares, by the full F# name.
#[derive(Default)]
struct Library {
    old: String,
    new: String,
    declared: BTreeMap<String, Declared>,
}

impl Library {
    fn declare(&mut self, of: &str, name: &str, declared: Declared) {
        self.declared.insert(format!("{of}.{name}"), declared);
    }

    /// The members of an older type or module, which nothing renames.
    fn declare_older(&mut self, of: &str, names: &[&str]) {
        for name in names {
            let ty = Ty::Byte;
            self.declare(
                of,
                name,
                Declared {
                    ty,
                    renamed: false,
                    obsolete: false,
                },
            );
        }
    }

    fn source(&self) -> String {
        format!("namespace Old\n{}\nnamespace New\n{}", self.old, self.new)
    }
}

/// How the two members of a type or module share names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Names {
    /// `O` compiles to `S`. `P` isn't renamed.
    Alone,
    /// Both compile to `S`.
    BothRenamed,
    /// `O` compiles to `S`, and the other is called `S`.
    OneRenamed,
    /// `O` compiles to `P`, and `P` to `O`.
    Swapped,
    /// As `Alone`, and the first member is called `get_Z`.
    LikeAccessor,
}

impl Names {
    /// The F# name of the first member.
    fn first(self) -> &'static str {
        match self {
            Names::LikeAccessor => "get_Z",
            _ => "O",
        }
    }

    /// Every name that a type or module of this kind, an older one or its base
    /// may have.
    fn used(self) -> Vec<&'static str> {
        let mut used = ALL.to_vec();
        if self == Names::LikeAccessor {
            used.push(self.first());
        }
        used
    }

    /// The F# name of the second member, and what each compiles to if it is
    /// renamed.
    fn of(self) -> (&'static str, &'static str, Option<&'static str>) {
        match self {
            Names::Alone | Names::LikeAccessor => ("P", "S", None),
            Names::BothRenamed => ("P", "S", Some("S")),
            Names::OneRenamed => ("S", "S", None),
            Names::Swapped => ("P", "P", Some("O")),
        }
    }
}

const ACCESSES: [&str; 3] = ["", "private ", "internal "];
const ALL: [&str; 5] = ["O", "P", "S", "Q", "R"];

fn attributes(names: &[Option<String>]) -> String {
    let names: Vec<&str> = names.iter().flatten().map(String::as_str).collect();
    if names.is_empty() {
        return String::new();
    }
    format!("    [<{}>]\n", names.join("; "))
}

fn compiled_name(name: Option<&str>) -> Option<String> {
    name.map(|name| format!("CompiledName(\"{name}\")"))
}

/// `source` as the contents of a module.
fn indented(source: &str) -> String {
    source.lines().map(|l| format!("    {l}\n")).collect()
}

/// What a type of the grid is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    /// With a base type that has the names too, if the members are of
    /// instances.
    Class,
    Generic,
    Measured,
    Struct,
    Record,
    Union,
    /// A class in a module. It writes the compiled names as sums of strings, and
    /// has `U` for `S`: a compiled name counts in the whole library.
    InModule,
    /// It inherits the members from a `Class`.
    Heir,
    /// It inherits them from a `Generic`.
    HeirOfGeneric,
}

/// A type of the grid: its name, and how to write it as a type.
struct Type {
    owner: Owner,
    is_static: bool,
    name: String,
    written: String,
    /// The names that the program uses.
    used: Vec<&'static str>,
}

/// The accessors of a property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Accessors {
    Get,
    Set,
    Both,
}

fn property(name: &str, is_static: bool, access: &str, accessors: Accessors, ty: Ty) -> String {
    let (get, set) = (
        format!("get () : {} = {}", ty.name(), ty.value()),
        format!("set (_: {}) = ()", ty.name()),
    );
    let with = match accessors {
        Accessors::Get => get,
        Accessors::Set => set,
        Accessors::Both => format!("{get}\n        and {set}"),
    };
    let (modifier, receiver) = if is_static {
        ("static ", "")
    } else {
        ("", "_.")
    };
    format!("    {modifier}member {access}{receiver}{name}\n        with {with}\n")
}

/// The library of properties, and its types.
fn properties() -> (Library, Vec<Type>) {
    use Accessors::{Both, Get, Set};
    let (mut library, mut types) = (Library::default(), Vec::new());
    library.old.push_str("type Base() =\n");
    let of_base = ["O", "P", "S", "U", "R", "get_Z"];
    for name in of_base {
        writeln!(library.old, "    member _.{name} = 4uy").unwrap();
    }
    library.declare_older("Old.Base", &of_base);

    let mut shapes = Vec::new();
    for names in [
        Names::Alone,
        Names::BothRenamed,
        Names::OneRenamed,
        Names::Swapped,
        Names::LikeAccessor,
    ] {
        for access in ACCESSES {
            for first in [Get, Set, Both] {
                for second in [Get, Set, Both] {
                    for is_static in [false, true] {
                        for ty in [Ty::Int, Ty::Text] {
                            for reversed in [false, true] {
                                // The two share nothing, so what the second
                                // is doesn't matter to the first.
                                if matches!(names, Names::Alone | Names::LikeAccessor)
                                    && (second != Get || ty != Ty::Int || reversed)
                                {
                                    continue;
                                }
                                let shape = (names, access, first, second, is_static, ty, reversed);
                                shapes.push((Owner::Class, shape));
                                // The kind of owner decides nothing else, so
                                // the others take one of each pair.
                                if access != "internal "
                                    && second != Set
                                    && reversed != (ty == Ty::Int)
                                {
                                    for owner in [
                                        Owner::Generic,
                                        Owner::Measured,
                                        Owner::Struct,
                                        Owner::Record,
                                        Owner::Union,
                                        Owner::InModule,
                                    ] {
                                        shapes.push((owner, shape));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    for (i, (owner, (names, access, first, second, is_static, ty, reversed))) in
        shapes.into_iter().enumerate()
    {
        let own = |name: &'static str| match (owner, name) {
            (Owner::InModule, "S") => "U",
            _ => name,
        };
        let (second_name, first_compiled, second_compiled) = names.of();
        let (second_name, first_compiled) = (own(second_name), own(first_compiled));
        let second_compiled = second_compiled.map(own);
        let mut members = [
            attributes(&[
                compiled_name(Some(first_compiled)),
                Some("System.Obsolete(\"old\")".to_string()),
            ]) + &property(names.first(), is_static, access, first, ty),
            attributes(&[compiled_name(second_compiled)])
                + &property(second_name, is_static, "", second, Ty::Text),
        ];
        if reversed {
            members.reverse();
        }
        let (modifier, receiver) = if is_static {
            ("static ", "")
        } else {
            ("", "_.")
        };
        let members = format!(
            "{}    {modifier}member {receiver}Q = 'q'\n    \
             {modifier}member {receiver}get_R() = 'r'\n",
            members.concat()
        );
        let name = format!("T{i}");
        let members = match owner {
            Owner::InModule => members.replace("CompiledName(\"", "CompiledName(\"\" + \""),
            _ => members,
        };
        let base = if is_static {
            ""
        } else {
            "    inherit Old.Base()\n"
        };
        let (head, parameter, argument) = match owner {
            Owner::Class | Owner::InModule => (format!("() =\n{base}"), "", ""),
            Owner::Generic => (format!("<'a>() =\n{base}"), "<'a>", "<int>"),
            Owner::Measured => (
                "<[<Measure>] 'u>() =\n".to_string(),
                "<[<Measure>] 'u>",
                "<1>",
            ),
            Owner::Struct => (" =\n    val Field: int\n".to_string(), "", ""),
            Owner::Record => (" =\n    { Field: int }\n".to_string(), "", ""),
            Owner::Union => (" =\n    | One\n    | Other\n".to_string(), "", ""),
            Owner::Heir | Owner::HeirOfGeneric => unreachable!("written below"),
        };
        if owner == Owner::Struct {
            library.new.push_str("[<Struct>]\n");
        }
        let source = format!("type {name}{head}{members}");
        let name = if owner == Owner::InModule {
            write!(library.new, "module N{i} =\n{}", indented(&source)).unwrap();
            format!("N{i}.{name}")
        } else {
            library.new.push_str(&source);
            name
        };
        let of = format!("New.{name}");
        library.declare(
            &of,
            names.first(),
            Declared {
                ty,
                renamed: true,
                obsolete: true,
            },
        );
        library.declare(
            &of,
            second_name,
            Declared {
                ty: Ty::Text,
                renamed: second_compiled.is_some(),
                obsolete: false,
            },
        );
        library.declare(
            &of,
            "Q",
            Declared {
                ty: Ty::Char,
                renamed: false,
                obsolete: false,
            },
        );
        let used: Vec<&str> = names.used().into_iter().map(own).collect();
        let mut older = |name: &str, parameter: &str| {
            let (module, name) = name.split_once('.').unwrap_or(("", name));
            let mut source = format!("type {name}{parameter}() =\n");
            for member in &used {
                writeln!(source, "    static member {member} = 4uy").unwrap();
            }
            if !module.is_empty() {
                source = format!("module {module} =\n{}", indented(&source));
            }
            library.old.push_str(&source);
        };
        older(&name, parameter);
        library.declare_older(&format!("Old.{name}"), &used);
        let heir = match owner {
            Owner::Class => Some(Owner::Heir),
            Owner::Generic => Some(Owner::HeirOfGeneric),
            _ => None,
        };
        if let Some(owner) = heir {
            let name = format!("H{i}");
            writeln!(library.new, "type {name}() =\n    inherit T{i}{argument}()").unwrap();
            writeln!(library.old, "type {name}() =").unwrap();
            for member in &used {
                writeln!(library.old, "    static member {member} = 4uy").unwrap();
            }
            library.declare_older(&format!("Old.{name}"), &used);
            types.push(Type {
                owner,
                is_static,
                written: name.clone(),
                name,
                used: used.clone(),
            });
        }
        types.push(Type {
            owner,
            is_static,
            written: format!("{name}{argument}"),
            name,
            used,
        });
    }
    (library, types)
}

/// The library of literals, and its modules.
fn literals() -> (Library, Vec<String>) {
    let (mut library, mut modules) = (Library::default(), Vec::new());
    let literal = |name: &str, compiled: Option<&str>, access: &str, ty: Ty| {
        attributes(&[Some("Literal".to_string()), compiled_name(compiled)])
            + &format!("    let {access}{name}: {} = {}\n", ty.name(), ty.value())
    };
    for names in [Names::Alone, Names::BothRenamed] {
        for access in ACCESSES {
            for ty in [Ty::Int, Ty::Text, Ty::Decimal] {
                for reversed in [false, true] {
                    // The other is a literal, or an ordinary value.
                    for is_value in [false, true] {
                        // The compiler can't write two fields of one name and
                        // type (FS2014).
                        if names == Names::BothRenamed && !is_value && ty == Ty::Text {
                            continue;
                        }
                        let name = format!("M{}", modules.len());
                        let of = format!("New.{name}");
                        let (_, first_compiled, second_compiled) = names.of();
                        let second_compiled = if is_value {
                            second_compiled.map(|_| "Z")
                        } else {
                            second_compiled
                        };
                        let mut members = [
                            literal("O", Some(first_compiled), access, ty),
                            if is_value {
                                attributes(&[compiled_name(second_compiled)])
                                    + "    let P = \"s\"\n"
                            } else {
                                literal("P", second_compiled, "", Ty::Text)
                            },
                        ];
                        if reversed {
                            members.reverse();
                        }
                        write!(
                            library.new,
                            "module {name} =\n{}{}",
                            members.concat(),
                            literal("Q", None, "", Ty::Char)
                        )
                        .unwrap();
                        library.declare(
                            &of,
                            "O",
                            Declared {
                                ty,
                                renamed: true,
                                obsolete: false,
                            },
                        );
                        library.declare(
                            &of,
                            "P",
                            Declared {
                                ty: Ty::Text,
                                // Only a property or literal gets no answer.
                                renamed: second_compiled.is_some() && !is_value,
                                obsolete: false,
                            },
                        );
                        library.declare(
                            &of,
                            "Q",
                            Declared {
                                ty: Ty::Char,
                                renamed: false,
                                obsolete: false,
                            },
                        );
                        writeln!(library.old, "module {name} =").unwrap();
                        for member in ALL {
                            library.old.push_str(&literal(member, None, "", Ty::Byte));
                        }
                        library.declare_older(&format!("Old.{name}"), &ALL);
                        modules.push(name);
                    }
                }
            }
        }
    }
    (library, modules)
}

/// One use of a name.
struct Use {
    /// The kind of use, which the counts are by.
    kind: String,
    name: TextRange,
    /// The use with what is in front of the name.
    whole: TextRange,
    /// The type or module that the name is looked up in, if it is written.
    of: Option<TextRange>,
}

/// The program that uses the members, and where.
#[derive(Default)]
struct Program {
    text: String,
    uses: Vec<Use>,
}

impl Program {
    fn add(&mut self, kind: &str, declaration: &str, of: Option<&str>, name: &str, rest: &str) {
        self.text.push_str(declaration);
        let at = |text: &str| TextSize::from(u32::try_from(text.len()).expect("a short program"));
        let start = at(&self.text);
        let of = of.map(|of| {
            self.text.push_str(of);
            let range = TextRange::new(start, at(&self.text));
            self.text.push('.');
            range
        });
        let name = {
            let start = at(&self.text);
            self.text.push_str(name);
            TextRange::new(start, at(&self.text))
        };
        self.text.push_str(rest);
        self.text.push('\n');
        self.uses.push(Use {
            kind: kind.to_string(),
            name,
            whole: TextRange::new(start, name.end()),
            of,
        });
    }
}

/// The uses of `Q` and `R`, by kind: how many borzoi answers, and how many there
/// are.
type Counts = BTreeMap<String, (usize, usize)>;

/// Compare borzoi's answers for `program` with F#'s. Returns the wrong ones and
/// the counts for `Q` and `R`.
fn grade(program: &Program, dll: &Path, library: &Library) -> (Vec<String>, Counts) {
    let system_runtime = ensure_system_runtime_dll();
    let netstandard = system_runtime.with_file_name("netstandard.dll");
    let bytes: Vec<Vec<u8>> = [system_runtime.as_path(), netstandard.as_path(), dll]
        .into_iter()
        .map(|path| std::fs::read(path).expect("read a library"))
        .collect();
    let views: Vec<Ecma335Assembly> = bytes
        .iter()
        .map(Vec::as_slice)
        .chain([fsharp_core_bytes()])
        .map(|bytes| Ecma335Assembly::parse(bytes).expect("parse a library"))
        .collect();
    let env = AssemblyEnv::from_views(&views).expect("read the libraries");
    let text = &program.text;
    let parsed = parse(text);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("an implementation file");
    let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
    let inferred = infer_file(&file, &resolved, &env, &PrecedingTypes::default());

    let path = fixture_file("renamed_members", text);
    let json = invoke_fcs_dump_with_refs("uses", &path, &[dll]);
    // What F# finds, by where the name ends: a member's full name, or `None`
    // for something of the file's own.
    let mut theirs: BTreeMap<usize, Option<String>> = BTreeMap::new();
    for u in parse_fcs_uses(&json, text) {
        let full = u.full_name.filter(|_| u.decl.is_none());
        theirs.insert(u.end, full);
    }

    let (mut wrong, mut counts) = (Vec::new(), Counts::new());
    for u in &program.uses {
        let label = || {
            let line = text[..usize::from(u.name.start())].matches('\n').count();
            let line = text.lines().nth(line).expect("the line");
            format!("{}: `{}` in `{line}`", u.kind, &text[u.name])
        };
        // F# can go to an older type of the name for the member.
        if let Some(of) = u.of
            && let Some(Resolution::Entity(ours)) = resolved.resolution_at(of)
        {
            let ours = env.entity_full_name(ours);
            let fsharps = theirs.get(&usize::from(of.end())).cloned().flatten();
            if fsharps.as_ref().is_some_and(|full| *full != ours) {
                wrong.push(format!("{}: `{ours}`, F#'s {fsharps:?}", label()));
            }
        }
        let fsharps = theirs.get(&usize::from(u.name.end()));
        let ours = inferred
            .member_resolution_at(u.name)
            .or_else(|| resolved.resolution_at(u.name))
            .or_else(|| resolved.resolution_at(u.whole));
        let is_answered = match ours {
            None | Some(Resolution::Deferred(_) | Resolution::Unresolved) => false,
            Some(Resolution::Member { parent, idx }) => {
                let member = env.member_at(parent, idx);
                let found = format!(
                    "{}.{}",
                    env.entity_full_name(parent),
                    env.member_display_name(parent, idx)
                );
                let (ty, obsolete): (_, Option<&Obsolete>) = match member {
                    Member::Property(p) => (&p.ty, p.obsolete.as_ref()),
                    Member::Field(f) => (&f.ty, f.obsolete.as_ref()),
                    Member::Method(m) => (&m.signature.return_type, m.obsolete.as_ref()),
                    Member::Event(_) => panic!("{}: an event", label()),
                };
                if fsharps != Some(&Some(found.clone())) {
                    wrong.push(format!("{}: `{found}`, F#'s {fsharps:?}", label()));
                } else {
                    match library.declared.get(&found) {
                        Some(d)
                            if !d.renamed
                                && d.ty.matches(ty)
                                && d.obsolete == obsolete.is_some() => {}
                        d => wrong.push(format!(
                            "{}: `{found}` with {ty:?}, {obsolete:?}, but it is {d:?}",
                            label()
                        )),
                    }
                }
                true
            }
            Some(Resolution::Local(_) | Resolution::Item(_)) => {
                if fsharps != Some(&None) {
                    wrong.push(format!("{}: the file's own, F#'s {fsharps:?}", label()));
                }
                true
            }
            Some(other) => panic!("{}: {other:?}", label()),
        };
        if ["Q", "R"].contains(&&text[u.name]) {
            let count = counts
                .entry(format!("{} {}", u.kind, &text[u.name]))
                .or_default();
            count.0 += usize::from(is_answered);
            count.1 += 1;
        }
    }
    (wrong, counts)
}

/// `unanswered` is the kinds of use for which borzoi never answers for `Q` or
/// `R`. It answers for every other one.
fn assert_right(
    (wrong, counts): (Vec<String>, Counts),
    unanswered: &[&str],
    dll: &Path,
    uses: usize,
) {
    let some: Vec<&str> = wrong.iter().map(String::as_str).take(60).collect();
    assert!(
        wrong.is_empty(),
        "{} wrong of {uses} uses of {}:\n{}",
        wrong.len(),
        dll.display(),
        some.join("\n")
    );
    let none: Vec<&str> = counts
        .iter()
        .filter(|(_, (answered, all))| {
            assert!(*answered == 0 || answered == all, "{counts:#?}");
            *answered == 0
        })
        .map(|(kind, _)| kind.as_str())
        .collect();
    assert_eq!(none, unanswered, "{}", dll.display());
}

/// These have no answer in a library where nothing is renamed either: a member
/// of a generic type, one of a type in a module that an older namespace has too,
/// unless the type is opened, a static that a type inherits, a name that a union,
/// record or struct lacks, and any name after an `open` of a module of which
/// the reader leaves out a member.
const UNANSWERED_PROPERTIES: [&str; 23] = [
    "instance of Generic Q",
    "instance of Generic R",
    "instance of HeirOfGeneric Q",
    "instance of HeirOfGeneric R",
    "instance of InModule Q",
    "instance of InModule R",
    "instance of Measured Q",
    "instance of Measured R",
    "instance of Record R",
    "instance of Struct R",
    "instance of Union R",
    "opened Generic Q",
    "opened Generic R",
    "opened Measured Q",
    "opened Measured R",
    "static of Generic Q",
    "static of Generic R",
    "static of Heir Q",
    "static of HeirOfGeneric Q",
    "static of InModule Q",
    "static of InModule R",
    "static of Measured Q",
    "static of Measured R",
];
const UNANSWERED_LITERALS: [&str; 4] = ["opened Q", "opened R", "pattern Q", "pattern R"];

#[test]
fn a_renamed_property_gets_no_answer() {
    let (library, types) = properties();
    let mut program = Program::default();
    program.text.push_str("module Use\nopen Old\nopen New\n");
    for (i, ty) in types.iter().enumerate() {
        for &name in &ty.used {
            // Of a type with a generic base type, borzoi takes the first name
            // of such a path for the type whatever it lacks, renamed or not.
            if ty.is_static && ty.owner == Owner::HeirOfGeneric && name == "R" {
                continue;
            }
            if ty.is_static {
                program.add(
                    &format!("static of {:?}", ty.owner),
                    &format!("let u{i}{name} () = "),
                    Some(&ty.written),
                    name,
                    "",
                );
            } else {
                program.add(
                    &format!("instance of {:?}", ty.owner),
                    &format!("let u{i}{name} (x: {}) = x.", ty.written),
                    None,
                    name,
                    "",
                );
            }
        }
    }
    for ty in types.iter().filter(|ty| ty.is_static) {
        writeln!(program.text, "module Open{} =", ty.name.replace('.', "_")).unwrap();
        for name in &ty.used {
            writeln!(program.text, "    let {name} = 4uy").unwrap();
        }
        writeln!(program.text, "    open type New.{}", ty.written).unwrap();
        for name in &ty.used {
            program.add(
                &format!("opened {:?}", ty.owner),
                &format!("    let use{name} () = "),
                None,
                name,
                "",
            );
        }
    }
    let dlls = build_with_reference_assembly(
        "renamed_properties_env",
        "RenamedProperties",
        &library.source(),
    );
    for dll in dlls {
        let graded = grade(&program, &dll, &library);
        assert_right(graded, &UNANSWERED_PROPERTIES, &dll, program.uses.len());
    }
}

#[test]
fn a_renamed_literal_gets_no_answer() {
    let (library, modules) = literals();
    let mut program = Program::default();
    program.text.push_str("module Use\nopen Old\nopen New\n");
    for module in &modules {
        for name in ALL {
            program.add(
                "in a module",
                &format!("let u{module}{name} () = "),
                Some(module),
                name,
                "",
            );
        }
        writeln!(program.text, "module Open{module} =").unwrap();
        writeln!(program.text, "    open Old.{module}\n    open New.{module}").unwrap();
        for name in ALL {
            program.add(
                "opened",
                &format!("    let use{name} () = "),
                None,
                name,
                "",
            );
            program.add(
                "pattern",
                &format!("    let match{name} v = match v with "),
                None,
                name,
                " -> 1 | _ -> 2",
            );
        }
    }
    let dlls =
        build_with_reference_assembly("renamed_literals_env", "RenamedLiterals", &library.source());
    for dll in dlls {
        let graded = grade(&program, &dll, &library);
        assert_right(graded, &UNANSWERED_LITERALS, &dll, program.uses.len());
    }
}
